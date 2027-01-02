//! Semantic checks for silent merge breaks. Owned by `swarm/seed/070-semantic-checks.md`.
//!
//! A merge can be textually clean and still break the code. After a merge,
//! [`check`] (one file) and [`check_merge`] (every file a merge changed, with a
//! cross-file pass) look for the three most common silent breaks:
//!
//! 1. [`FindingKind::BrokenReference`]: one side renamed or deleted a symbol,
//!    or removed the import that bound it, and the merged code still uses it,
//!    more often than that side's own version did (so the other side added
//!    the use).
//!    Across files, also: a definition some input version has (an entity,
//!    or a Go struct field or interface method) that no merged file has,
//!    while a merged file uses it more often than every version without it,
//!    as when a conflict resolution in one file drops a field that code kept
//!    from the other side reads in another file.
//!    Across a `package.json`, also: an import a side added of an npm
//!    package that the merged `package.json` no longer declares, as when
//!    the other side removed it (see the `npm_deps` module).
//!    A JavaScript private name (`#k`) is looked up in the classes around
//!    each use instead (see the `privates_ecma` module).
//!    A Python import a side added of a name or module that the other side
//!    moved elsewhere counts too (see the `moved_import_python` module).
//! 2. [`FindingKind::DuplicateDefinition`]: both sides added a definition with
//!    the same name and the merged file defines it more often than either
//!    side does. Across files this is only reported for Go, where every file
//!    of a directory shares one package. Two different additions that the
//!    merge resolved to one definition are a [`FindingKind::BothEdited`]
//!    review warning instead.
//! 3. [`FindingKind::BothEdited`]: both sides edited the same function, method
//!    or other definition differently. The merge may be clean, but the
//!    combined change was never seen by either author, so it needs review.
//!    Also a member that one side renamed on every use in a file, while the
//!    other added a use of the old name (see the `renamed_member` module).
//! 4. [`FindingKind::ArityMismatch`]: one side changed a function's
//!    parameters, the other side added calls with the old argument count,
//!    and the merge kept them (see the `arity` module).
//! 5. [`FindingKind::MissingField`]: one side added a required field to a
//!    struct (Rust struct, Go struct, TypeScript interface, object type or the
//!    public instance data fields of a class) or removed one, the other side
//!    added a struct literal written for the old fields, and the merge kept it.
//!    TypeScript class shapes ignore static members and ordinary constructors,
//!    but are unknown with inheritance, non-public fields, constructor
//!    parameter properties, instance methods or unreadable members (see the
//!    `fields` module).
//! 6. [`FindingKind::LockfileMismatch`]: a merged npm lockfile whose
//!    recorded specs or installed versions (including v1) disagree with the merged
//!    `package.json`, which `npm ci` rejects (see the `npm_lock` module).
//!
//! 7. [`FindingKind::PinMismatch`]: a Python package pinned to one version
//!    in every file before and on both sides, but to different versions
//!    across `requirements*.txt`, `pyproject.toml`, constraints files and
//!    `manifest.json` after the merge (see the `py_pins` module).
//!
//! Findings are warnings: they never change a merge result. The merge driver
//! does not run these checks; `yonk check` does, after a merge or on a PR, and
//! exits 2 on a broken reference or duplicate definition (`--strict` adds
//! [`FindingKind::BothEdited`]).
//!
//! # Heuristic, not a type checker
//!
//! References are tree-sitter identifier nodes (including property, field and
//! type identifiers), compared by name only. The trade-offs:
//!
//! - **False positives.** A removed method `run` collides with any other
//!   `x.run` the other side adds, and a removed name that is still imported
//!   from elsewhere or shadowed by a local looks like a dangling use. To keep
//!   these down, a name only counts as removed when no file of the merge still
//!   defines it, and a use only counts when the merged file has more of them
//!   than the removing side had, in a file whose language can refer to a
//!   definition that is gone: the same one, with TypeScript, TSX and
//!   JavaScript as one (bead yonk-1lp83.410). For a name that only members
//!   had (methods and fields), a use proven to be of something else does not
//!   count: in Go one qualified by an imported package (`fmt.Errorf`) or by a
//!   local whose type is from a package outside the merge (`t.Logf` of a
//!   `*testing.T`), a parameter or a local, and the field of another struct,
//!   such as a test's table (bead yonk-1lp83.411),
//!   in TypeScript and JavaScript a bare name the file binds itself, and in
//!   Java a parameter, a local or the key of an annotation (see the
//!   `foreign_java` module). For a name that only top-level definitions had,
//!   it is the other way round: in TypeScript and JavaScript a member
//!   (`a.slug`, a key, a type's member, a JSX attribute) and a name the file
//!   binds itself do not count, unless they may be read off a module (see the
//!   `foreign_ecma` module). A Go field or method whose owner can't be told
//!   (`x := load(); x.name`) counts only if no other struct in reach has a
//!   field of that name: one in the same function, or at package level in the
//!   same or an imported package. So a real break beside such a struct can be
//!   missed. Files that the merge doesn't change are not seen: a use of a
//!   struct declared there still counts.
//! - **False negatives.** Uses through strings, reflection, `getattr`,
//!   computed properties or files outside the merge are invisible. Symbols
//!   defined only in a file that fails to parse (or is in an unsupported
//!   language) are treated as possibly still defined, so their uses are not
//!   reported. Prose files (`.md`, `.markdown`, `.rst`, `.txt`, `.adoc`) are
//!   the exception: they can't define a code binding, so they are not
//!   consulted. In a YAML file only a name that is a whole mapping key or a
//!   whole scalar counts, as an OpenAPI schema or `operationId` names
//!   generated code; one inside a sentence, a comment or a block scalar, as
//!   in a changelog entry, does not (bead yonk-z9wn5.16).
//! - Go's cross-file duplicate check treats a directory as one package. It
//!   skips `_test.go` files and the repeatable names `init` and `_`, but
//!   files split by build tags (`x_linux.go` / `x_windows.go`) can still
//!   produce a false duplicate.
//! - C# has overloads, partial types, extension methods and usings in other
//!   files, so names alone say little: only what the merge's own files prove
//!   is reported, and some kinds not at all (see the `csharp` module).
//! - A file whose merged text does not parse (conflict markers, or a merge
//!   that broke the syntax) gets no findings: the conflict already demands a
//!   human, and the entities can't be trusted.
//!
//! Nothing here panics on user input; unparseable or oversized input yields no
//! findings rather than an error.
//!
//! # Cost
//!
//! Each version of a file is parsed exactly once, into entities and the
//! syntax tree they came from (`parse_with_tree`). Identifier counts,
//! import bindings and Go members walk that same tree, never a fresh parse.
//! Only the broken-reference checks use them, and only for a name that went
//! missing (or when a side changed its imports or a Go type), so the walk is
//! lazy, per file and version, the first time it is needed: a merge with no
//! renamed or deleted symbol (the common case) walks no tree at all.

use crate::matching::{match_entities_with, Change, MatchOptions, Sources};
use crate::parse::{parse_with_tree, Kept, Parsed};
use crate::{Entity, EntityKind, Language};
use serde::Serialize;
use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tree_sitter::{Node, Tree};

mod action_inputs;
mod annotations_java;
pub(crate) mod arity;
mod async_ecma;
mod async_iter_ecma;
mod async_python;
mod async_rust;
mod attrs_python;
mod await_sync_python;
mod cargo_deps;
mod cargo_features;
mod cases_ecma;
mod cases_go;
mod cases_rust;
mod commonjs;
mod compare_go;
mod compose_refs;
mod config_dups;
mod const_ecma;
mod const_fn_rust;
mod context_python;
pub mod crossfile_conflicts;
pub(crate) mod csharp;
mod css_modules;
mod dataclass_python;
mod deleted_file_import_ecma;
mod derives_rust;
mod dict_dups_python;
mod dict_keys_python;
mod discriminants_rust;
mod docker_stages;
mod dups_csharp;
mod dups_ecma;
mod dups_go;
mod dups_java;
mod dups_jsx;
mod dups_python;
mod dups_test_go;
mod dyn_rust;
mod embed_go;
mod enum_lookup_python;
mod exhaustive_ecma;
mod exhaustive_java;
mod exhaustive_rust;
mod field_dups_rust;
mod field_type_go;
pub(crate) mod fields;
mod fields_use_rust;
mod file_refs;
mod final_java;
mod foreign_ecma;
mod foreign_go;
mod foreign_java;
mod foreign_python;
mod foreign_rust;
mod frozen_python;
mod func_value_go;
mod generics_ecma;
mod generics_go;
mod generics_java;
mod generics_rust;
mod go_deps;
mod impls_ecma;
mod impls_go;
mod impls_java;
mod impls_python;
mod impls_rust;
mod imports;
pub(crate) use imports::lost_uses;
mod interface_method_go;
mod keys_ecma;
mod kwargs_python;
mod lambda_final_java;
mod locals_ecma;
mod locals_go;
mod locals_python;
mod locals_rust;
mod macro_args_rust;
mod make_targets;
mod make_vars;
mod member_kind_ecma;
mod member_kind_go;
mod member_kind_python;
mod migrations_alembic;
mod migrations_django;
mod migrations_sql;
mod modifiers_java;
mod moved_import_ecma;
mod moved_import_go;
mod moved_import_java;
mod moved_import_python;
mod moved_item_rust;
mod mut_rust;
mod namedtuple_python;
mod new_ecma;
pub mod npm_deps;
mod npm_lock;
mod npm_scripts;
mod nullable_ecma;
mod object_args_ecma;
mod openapi_refs;
mod override_java;
mod package_clause_go;
mod package_moved_go;
mod param_types_ecma;
mod param_types_go;
mod param_types_java;
mod param_types_rust;
mod patch_python;
mod paths_rust;
mod pattern_rust;
mod pick_ecma;
mod private_mod_rust;
pub(crate) mod privates_ecma;
mod props_jsx;
mod proto_numbers;
mod py_deps;
mod py_pins;
mod pyproject_scripts;
mod readonly_ecma;
mod receiver_go;
mod record_ecma;
mod record_java;
mod reexport_dups_ecma;
mod renamed_member;
mod renamed_type_csharp;
pub use renamed_type_csharp::{use_of_renamed_type, RenamedType, Unread};
mod results_go;
mod results_java;
mod results_python;
mod results_rust;
mod return_shape_ecma;
mod reusable_workflows;
mod shape_go;
mod shape_python;
mod static_ecma;
mod super_ecma;
mod super_java;
mod terraform_refs;
#[cfg(test)]
mod tests;
mod through_ecma;
mod throws_java;
mod tuple_ecma;
mod type_only_ecma;
mod union_ecma;
mod unsafe_rust;
mod unused_import_go;
mod unused_local_go;
mod variant_kind_rust;
mod visibility_ecma;
mod visibility_java;
mod visibility_rust;
mod workflow_needs;

/// Files with any version larger than this are skipped, like the merge's own
/// line-level fallback threshold.
pub const MAX_FILE_BYTES: usize = 1024 * 1024;

/// Which silent break a [`Finding`] reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum FindingKind {
    /// A use of a symbol that one side renamed or deleted.
    BrokenReference,
    /// The same name defined differently by both sides.
    DuplicateDefinition,
    /// Both sides edited the same definition, or one added a use of a member
    /// that the other renamed on every use in the file.
    BothEdited,
    /// A call whose argument count a signature changed by the other side
    /// no longer accepts.
    ArityMismatch,
    /// A struct literal that misses a field (or sets a removed one) after
    /// the other side changed the struct's fields.
    MissingField,
    /// An npm lockfile whose recorded dependencies no longer match the
    /// merged `package.json`.
    LockfileMismatch,
    /// A Python pin the merged files no longer agree on.
    PinMismatch,
}

impl FindingKind {
    /// Short, stable label for warnings and JSON.
    pub fn label(self) -> &'static str {
        match self {
            FindingKind::BrokenReference => "broken-reference",
            FindingKind::DuplicateDefinition => "duplicate-definition",
            FindingKind::BothEdited => "both-edited",
            FindingKind::ArityMismatch => "arity-mismatch",
            FindingKind::MissingField => "missing-field",
            FindingKind::LockfileMismatch => "lockfile-mismatch",
            FindingKind::PinMismatch => "pin-mismatch",
        }
    }
}

/// One merge side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum MergeSide {
    Ours,
    Theirs,
}

impl MergeSide {
    fn name(self) -> &'static str {
        match self {
            MergeSide::Ours => "ours",
            MergeSide::Theirs => "theirs",
        }
    }

    fn other(self) -> Self {
        match self {
            MergeSide::Ours => MergeSide::Theirs,
            MergeSide::Theirs => MergeSide::Ours,
        }
    }

    fn version(self) -> usize {
        match self {
            MergeSide::Ours => OURS,
            MergeSide::Theirs => THEIRS,
        }
    }
}

/// A possible silent break found in a merge.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct Finding {
    /// The file the finding is in, when known ([`check_merge`] sets it).
    pub path: Option<String>,
    pub kind: FindingKind,
    /// The symbol involved: a plain name for references, the entity name
    /// (`Class.method`) for definitions.
    pub symbol: String,
    /// The side that caused it, for [`FindingKind::BrokenReference`] the side
    /// that removed the symbol.
    pub side: Option<MergeSide>,
    /// Human-readable explanation.
    pub message: String,
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(path) = &self.path {
            write!(f, "{path}: ")?;
        }
        write!(f, "{}: {}", self.kind.label(), self.message)
    }
}

/// The four versions of one file in a merge. Use an empty string for a
/// version where the file does not exist.
#[derive(Debug, Clone, Copy)]
pub struct FileVersions<'a> {
    /// Repository-relative path; its file name or extension picks the language.
    pub path: &'a str,
    pub base: &'a str,
    pub ours: &'a str,
    pub theirs: &'a str,
    pub merged: &'a str,
}

/// Check one file. Findings carry no path.
pub fn check(lang: Language, base: &str, ours: &str, theirs: &str, merged: &str) -> Vec<Finding> {
    check_parsed(lang, [base, ours, theirs, merged], [None, None, None, None])
}

/// [`check`] for versions the caller already parsed (the merge driver,
/// which parses base, ours and theirs for the entity merge and the result
/// for validation): `parsed[v]`, when given, must be
/// [`parse_with_tree`] of `src[v]`. Those versions are not parsed again;
/// the others are parsed here, once.
pub(crate) fn check_parsed(
    lang: Language,
    src: [&str; 4],
    parsed: [Option<&Parsed>; 4],
) -> Vec<Finding> {
    check_parsed_with(lang, src, parsed, &Context::default())
}

/// [`check_parsed`] for validating a clean entity merge, which git's line
/// merge replaces when it is rejected: it also reports a name rebound to a
/// global (see [`broken_imports`], bead yonk-js91). Git's own clean result
/// and `yonk check` keep [`check_parsed`]'s rule, so this never adds a
/// conflict git does not have.
///
/// Bead yonk-6fm5 decided to keep that split. A rebound name is still
/// bound, so it is no broken reference: whether the other side's new uses
/// still work depends on the global's API, which a name-only check can't
/// see (vitest's global `expect` takes chai's `.to.equal` and
/// `.to.deep.eq`; jest's does not). Rejecting a clean entity merge for it
/// costs nothing (git's line merge decides); making `merge::unbound`
/// conflict where git is clean, or failing `yonk check` (exit 2), would
/// for every vitest migration. Pinned by `rebound_import_is_validation_only`
/// (checks tests) and `rebound_import_keeps_gits_clean_result`
/// (`merge::unbound` tests).
///
/// Bead yonk-c8zn considered an advisory (non-failing) `yonk check` note
/// for it when the repository config names jest, and decided against it.
/// Under jest, chai-style uses of the runner's global (`expect(x).to`) fail
/// loudly the first time the test runs (`to` is undefined), so the break is
/// not silent, which is what `yonk check` exists to catch. Under vitest
/// they work, and with no readable config (computed or absent, see
/// `verify::ecma_config`) the note could not tell. A note also needs a new
/// non-failing finding kind, which every `!= BothEdited` break filter
/// (merge driver, `yonk check`, `yonk merge`, bench, wasm) would have to
/// learn, or it would fail checks and turn clean merges into conflicts.
/// Pinned by `rebound_import_not_reported_by_check_merge` (checks tests).
pub(crate) fn check_parsed_strict(
    lang: Language,
    src: [&str; 4],
    parsed: [Option<&Parsed>; 4],
) -> Vec<Finding> {
    let context = Context {
        rebound_imports: true,
        ..Context::default()
    };
    check_parsed_with(lang, src, parsed, &context)
}

fn check_parsed_with(
    lang: Language,
    src: [&str; 4],
    parsed: [Option<&Parsed>; 4],
    context: &Context,
) -> Vec<Finding> {
    let mut analyses = Vec::new();
    let mut opaque = Vec::new();
    match analyze_parsed(lang, None, src, parsed) {
        Some(a) => analyses.push(a),
        None => opaque.push(src[MERGED]),
    }
    run(&analyses, &opaque, context)
}

/// Check every file a merge changed, including cross-file uses of renamed or
/// deleted symbols. Files in unsupported languages yield no findings but are
/// still consulted, by plain text search, before a symbol counts as gone,
/// except prose files and the prose in YAML files.
pub fn check_merge(files: &[FileVersions]) -> Vec<Finding> {
    check_merge_with(files, None)
}

/// Read access to files of the repository that the merge did not change,
/// for context the checks need beyond the merge's own files: the `go.mod`
/// files that decide how Go import paths resolve (bead yonk-x9h4), and the
/// Python modules imported decorators come from (bead yonk-hpd5), and
/// the `package.json` or npm lockfile beside a changed one (bead yonk-g848),
/// and modules with a constant object that spreads a changed one, or is spread
/// beside it (bead yonk-z9wn5.20), and the Java files that may declare a class
/// a side moved to another package (bead yonk-g4j6f), and the TypeScript files
/// that may declare the function or class of a new call with a string that a
/// union lost (bead yonk-1lp83.239).
/// Such files are only consulted, never checked, and never count as a
/// place a symbol is still used. Only
/// [`in_merged_tree`](RepoFiles::in_merged_tree) is about the files the merge
/// changed.
pub trait RepoFiles {
    /// Candidate workspace manifests in this revision, repository-relative.
    fn package_manifests(&self) -> Vec<String> {
        Vec::new()
    }

    /// The repository-relative paths of the files in this revision whose file
    /// name is one of `names`, including any that [`read`](Self::read) would
    /// not return. `None` if they can't be listed.
    fn files_named(&self, names: &[String]) -> Option<Vec<String>> {
        let _ = names;
        None
    }

    /// The repository-relative paths of the files directly in `dir` (`""` is
    /// the root; no trailing slash) in this revision, without subdirectories.
    /// A directory that does not exist gives an empty list. Files the merge
    /// changed are left out, unlike in [`files_named`](Self::files_named), so
    /// a caller must add the merge's own files. `None`, which must never be
    /// read as "empty", if the directory can't be listed: an error, `dir` is a
    /// submodule or lies in one (in this revision, or in a submodule either side
    /// of the merge added, changed or removed), or a changed file directly in it
    /// was left out of the merge's files (in conflict, or not UTF-8), so that
    /// the caller can't add it.
    fn files_in(&self, dir: &str) -> Option<Vec<String>> {
        let _ = dir;
        None
    }

    /// The repository-relative paths of the files at any depth below `dir`
    /// (`""` is the root; no trailing slash) in this revision, by the rules of
    /// [`files_in`](Self::files_in): files the merge changed are left out, and
    /// a directory that does not exist gives an empty list. `None`, which must
    /// never be read as "empty", if they are not all known: an error, a
    /// submodule at, above or below `dir` (here too, also one only the merge
    /// touched), or a changed file below it that was left out of the merge's
    /// files.
    fn files_under(&self, dir: &str) -> Option<Vec<String>> {
        let _ = dir;
        None
    }

    /// Those of the repository-relative `paths` that the merge's result has,
    /// including empty files and files the merge changed: [`FileVersions`] has
    /// the same empty text for an empty file and a missing one. `None`, which
    /// must never be read as "none of them", if that is unknown: an error, or
    /// this reads any other tree than the merge's result. Our tree, for one,
    /// still has the files theirs deleted.
    fn in_merged_tree(&self, paths: &[String]) -> Option<Vec<String>> {
        let _ = paths;
        None
    }

    /// The text of each repository-relative path, in order: `None` for a
    /// path that does not exist or cannot be read as text.
    fn read(&self, paths: &[String]) -> Vec<Option<String>>;
}

/// Whether the file `path` is directly in `dir`, as [`RepoFiles::files_in`]
/// means it (`""` is the root).
pub fn is_in_dir(path: &str, dir: &str) -> bool {
    path.rsplit_once('/').map_or("", |(parent, _)| parent) == dir
}

/// Whether the file `path` is at any depth below `dir`, as
/// [`RepoFiles::files_under`] means it (`""` is the root).
pub fn is_under_dir(path: &str, dir: &str) -> bool {
    dir.is_empty()
        || path
            .strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Whether a submodule at `submodule` makes the files of `dir` unknown: it is
/// at or above `dir`, or, for [`RepoFiles::files_under`] (`deep`), below it.
pub fn submodule_hides(submodule: &str, dir: &str, deep: bool) -> bool {
    submodule == dir || is_under_dir(dir, submodule) || (deep && is_under_dir(submodule, dir))
}

/// [`check_merge`], with `repo` for the unchanged files the checks need:
/// each `go.mod` in the directory of a Go file of the merge or above it,
/// which [`check_merge`] alone only sees when the merge changed it, and
/// each Python module a bare `@name` decorator of the merge is imported
/// from (`from .deco import logged`), so the arity check can tell a
/// pass-through decorator there (bead yonk-hpd5), and, when a merged
/// `package.json` lost a declaration, each unchanged `package.json` above a
/// script of the merge (bead yonk-o8vv), and the unchanged `package.json`
/// or npm lockfile beside a changed one (bead yonk-g848), and, when a file of
/// the merge reads a key that a changed TypeScript or JavaScript constant
/// object lost, the modules that may declare the object it reads it off, and
/// those of the objects that one spreads (bead yonk-z9wn5.20), and, when a side
/// moved a Java class that the other imports from its old package, the files
/// named like the class (bead yonk-g4j6f), and, when a finding rests on an
/// import of a directory's index file (`./b` for `b/index.ts`), the files that
/// would win over it (`b.ts`, or for a `require` also `b.json` and the
/// `package.json` in the directory; bead yonk-1lp83.65), and, when a side added
/// a call with a string that the other removed from a TypeScript union, the
/// files its function or class may be imported from, and those that would make
/// an import on the way to the union ambiguous (bead yonk-1lp83.239), and, when
/// a side renamed a C# type that the other uses in new code, the files named
/// like the type. At most twelve calls to [`RepoFiles::read`] (one for Go, Python and npm-dependency context,
/// two for such modules, one for workspace members after listing paths, one
/// for the lockfile check, one each for such Java and C# files, and one each for the moved
/// imports, the interface members and the CommonJS exports that rest on an
/// index file, and two for such calls), and none when no such file is wanted.
/// More only when a side added a lookup of a member that a type lost
/// (`T['b']`), and imports the type through unchanged index files: one or two
/// for each such file.
pub fn check_merge_in(files: &[FileVersions], repo: &dyn RepoFiles) -> Vec<Finding> {
    check_merge_with(files, Some(repo))
}

/// [`check_merge`], or [`check_merge_in`] with a repository: without one,
/// no file beyond the merge is looked for (no decorator walk either).
fn check_merge_with(files: &[FileVersions], repo: Option<&dyn RepoFiles>) -> Vec<Finding> {
    check_merge_threads(files, repo, analysis_threads(files))
}

/// Whether a version of `f` is too large to be analyzed.
fn is_large(f: &FileVersions) -> bool {
    [f.base, f.ours, f.theirs, f.merged]
        .iter()
        .any(|t| t.len() > MAX_FILE_BYTES)
}

/// How many bytes of source text one [`check_merge`] keeps the syntax trees
/// of. A tree takes 50 to 60 times its source text, so this is about half a
/// gigabyte. Files past it are parsed again whenever a check needs a tree of
/// theirs, one file at a time ([`FileAnalysis::tree`]); not through an LRU
/// cache, which would always miss, as every check scans the files in order.
const TREE_BUDGET_BYTES: usize = 8 * 1024 * 1024;

/// [`check_merge_with`], analyzing the files on up to `threads` threads
/// (1: all on the calling thread). The cross-file passes always run on the
/// calling thread, over the analyses in input order, so the findings and
/// their order do not depend on `threads` (bead yonk-slg.70).
fn check_merge_threads(
    files: &[FileVersions],
    repo: Option<&dyn RepoFiles>,
    threads: usize,
) -> Vec<Finding> {
    check_merge_budget(files, repo, threads, TREE_BUDGET_BYTES)
}

/// [`check_merge_threads`], keeping the syntax trees of at most
/// `tree_budget` bytes of source text ([`kept_trees`]). The findings do not
/// depend on it (bead yonk-w08aq).
fn check_merge_budget(
    files: &[FileVersions],
    repo: Option<&dyn RepoFiles>,
    threads: usize,
    tree_budget: usize,
) -> Vec<Finding> {
    let mut large: Vec<FileVersions> = Vec::new();
    let mut analyses = Vec::with_capacity(files.len());
    let mut yaml: Vec<String> = Vec::new();
    let mut opaque = Vec::new();
    let keep = kept_trees(files, tree_budget);
    let analyzed = analyze_files(files, &keep, threads);
    for (f, analysis) in files.iter().zip(analyzed) {
        if analysis.is_none() && is_large(f) {
            large.push(*f);
        }
        match analysis {
            Some(a) => analyses.push(a),
            None if is_prose_path(f.path) => {} // can't define a binding
            None if is_yaml_path(f.path) => yaml.push(yaml_names(f.merged)),
            None => opaque.push(f.merged),
        }
    }
    opaque.extend(yaml.iter().map(String::as_str));
    // Only when a merged package.json lost a declaration (bead yonk-o8vv).
    let manifests = npm_deps::Manifests::of(files);
    let in_merge: HashSet<&str> = files.iter().map(|f| f.path).collect();
    let (wanted, go_mods, py_end, read) = match repo {
        None => (Vec::new(), 0, 0, Vec::new()),
        Some(repo) => {
            let mut wanted = unchanged_go_mods(files);
            let go_mods = wanted.len();
            wanted.extend(
                arity::py_decorator_modules(&analyses)
                    .into_iter()
                    .filter(|p| !in_merge.contains(p.as_str())),
            );
            let py_end = wanted.len();
            if let Some(m) = &manifests {
                wanted.extend(m.unchanged_wanted(files));
            }
            let read = if wanted.is_empty() {
                Vec::new()
            } else {
                repo.read(&wanted)
            };
            (wanted, go_mods, py_end, read)
        }
    };
    let npm_repo: Vec<(&str, Option<&str>)> = wanted
        .iter()
        .zip(&read)
        .skip(py_end)
        .map(|(path, text)| {
            let text = text.as_deref().filter(|t| t.len() <= MAX_FILE_BYTES);
            (path.as_str(), text)
        })
        .collect();
    let mut known: Vec<FileVersions> = files.to_vec();
    let mut py_repo: Vec<(&str, &str)> = Vec::new();
    for (i, (path, text)) in wanted.iter().zip(&read).enumerate() {
        let Some(text) = text.as_deref().filter(|t| t.len() <= MAX_FILE_BYTES) else {
            continue;
        };
        if i >= py_end {
            continue;
        }
        if i >= go_mods {
            py_repo.push((path, text));
            continue;
        }
        known.push(FileVersions {
            path,
            base: text,
            ours: text,
            theirs: text,
            merged: text,
        });
    }
    let modules = arity::go_modules(&known);
    let context = Context {
        go_modules: modules,
        py_modules: &py_repo,
        rebound_imports: false,
        repo,
        changed: in_merge,
        large,
    };
    let mut out = run(&analyses, &opaque, &context);
    moved_import_java::moved_classes(files, &analyses, &opaque, repo, &mut out);
    if let Some(repo) = repo {
        keys_ecma::spread_from_repo(files, &analyses, &opaque, repo, &mut out);
    }
    if let Some(m) = manifests {
        npm_deps::missing_dependencies(m, &npm_repo, repo, &analyses, &mut out);
    }
    npm_lock::lockfile_mismatches(files, repo, &mut out);
    proto_numbers::reused_numbers(files, &mut out);
    py_pins::pin_mismatches(files, &mut out);
    py_deps::removed_requirements(files, repo, &analyses, &mut out);
    go_deps::removed_modules(&known, &analyses, repo, &mut out);
    // After `run`: it replaces what other checks said of the package's names.
    package_moved_go::run(&known, &analyses, &context.go_modules, repo, &mut out);
    cargo_deps::run(files, &analyses, repo, &mut out);
    config_dups::repeated_keys(files, &mut out);
    workflow_needs::removed_needs(files, &mut out);
    compose_refs::run(files, repo, &mut out);
    // After `run`: it skips an import that another check reported.
    deleted_file_import_ecma::run(files, &analyses, repo, &mut out);
    file_refs::run(files, repo, &mut out);
    migrations_sql::run(files, repo, &mut out);
    docker_stages::run(files, &mut out);
    make_targets::run(files, repo, &mut out);
    reusable_workflows::run(files, &mut out);
    npm_scripts::run(files, repo, &mut out);
    embed_go::run(files, &analyses, repo, &mut out);
    action_inputs::run(files, repo, &mut out);
    cargo_features::run(files, repo, &mut out);
    css_modules::run(files, &analyses, repo, &mut out);
    make_vars::run(files, repo, &mut out);
    openapi_refs::run(files, repo, &mut out);
    pyproject_scripts::run(files, &analyses, repo, &mut out);
    terraform_refs::run(files, repo, &mut out);
    // Last: it skips a name that another check reported.
    renamed_member::run(&analyses, &mut out);
    out.sort();
    out.dedup();
    out
}

/// Below this many bytes over all versions of all files in a supported
/// language, [`check_merge`] analyzes on the calling thread: a thread start
/// (and its own parser setup) costs about as much as parsing a few
/// kilobytes.
const PARALLEL_MIN_BYTES: usize = 16 * 1024;

/// The most threads one [`check_merge`] analyzes files on.
const MAX_THREADS: usize = 16;

/// Stack size of the analysis threads: the usual main-thread size, so a
/// deep syntax tree fares no worse there than on the calling thread.
const THREAD_STACK_BYTES: usize = 8 * 1024 * 1024;

/// How many threads [`check_merge`] should analyze `files` on: one per
/// core, at most one per file in a supported language and
/// [`MAX_THREADS`], and 1 for a small merge or an overloaded machine.
fn analysis_threads(files: &[FileVersions]) -> usize {
    let (mut parsed, mut bytes) = (0usize, 0usize);
    for f in files {
        if Language::from_path(Path::new(f.path)).is_some() {
            parsed += 1;
            bytes += [f.base, f.ours, f.theirs, f.merged]
                .iter()
                .map(|s| s.len())
                .sum::<usize>();
        }
    }
    if parsed < 2 || bytes < PARALLEL_MIN_BYTES {
        return 1;
    }
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    analysis_workers(parsed, cores)
}

/// Keep the original cutoff until the yonk-jsyi follow-up measures
/// parallel check_merge analysis under load independently of parsing.
pub const MAX_ANALYSIS_LOAD_PER_CORE: f64 = 1.0;

fn analysis_workers(parsed: usize, cores: usize) -> usize {
    if cores <= 1
        || !crate::parse::load_allows_threads(
            cores,
            crate::parse::load_average(),
            MAX_ANALYSIS_LOAD_PER_CORE,
        )
    {
        return 1;
    }
    cores.min(MAX_THREADS).min(parsed)
}

/// Whether `path` is prose by its extension. Prose can name a code binding
/// but never define it, so it must not hide a broken reference (bead
/// yonk-9wrr, flask daca74d93a0e). `.mdx` and `.ipynb` hold code, so they
/// stay opaque, as does any unknown or missing extension. YAML is in between:
/// see [`yaml_names`].
fn is_prose_path(path: &str) -> bool {
    has_extension(path, &["md", "markdown", "rst", "txt", "adoc"])
}

fn is_yaml_path(path: &str) -> bool {
    has_extension(path, &["yaml", "yml"])
}

/// Whether `path` has one of `extensions`, in any case.
fn has_extension(path: &str, extensions: &[&str]) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| extensions.iter().any(|e| ext.eq_ignore_ascii_case(e)))
}

/// The names a YAML text may define in code, one per line: every mapping key
/// and scalar that is a single identifier. Code generators read such names
/// (`operationId: getPet`, a schema key `Pet:`) and their output may not be in
/// the merge. A name inside a sentence, a comment or a block scalar defines
/// nothing, so a changelog entry must not hide a broken reference (bead
/// yonk-z9wn5.16).
///
/// A line scanner, not a YAML parser: where a line can be read two ways it
/// keeps the name, which keeps the checks silent.
fn yaml_names(text: &str) -> String {
    let mut names = Vec::new();
    // The column a block scalar's lines are indented past, while in one.
    let mut block: Option<usize> = None;
    // Open brackets of a flow collection that spans lines.
    let mut depth = 0;
    for line in text.trim_start_matches('\u{feff}').split(['\n', '\r']) {
        let mut rest = line.trim_start();
        let mut column = line.len() - rest.len();
        if rest.is_empty() || block.is_some_and(|owner| column > owner) {
            continue;
        }
        block = None;
        if rest.starts_with('#') {
            continue;
        }
        if depth > 0 {
            yaml_flow_names(rest, &mut names);
            depth = yaml_depth(depth, rest);
            continue;
        }
        let mut owner = None;
        while let Some(after) = rest.strip_prefix(['-', '?']) {
            let next = after.trim_start();
            if next.len() == after.len() && !after.is_empty() {
                break; // `-1` or `--flag`, not a list item
            }
            owner = Some(column);
            column += rest.len() - next.len();
            rest = next;
        }
        let rest = yaml_without_properties(rest);
        let (key, value) = if rest.starts_with(['[', '{']) {
            (None, rest)
        } else {
            yaml_split_key(rest)
        };
        if let Some(key) = key {
            push_name(key, &mut names);
            owner = Some(column);
        }
        let value = yaml_without_properties(value);
        if value.starts_with(['[', '{']) {
            yaml_flow_names(value, &mut names);
            depth = yaml_depth(0, value);
        } else if key.is_none() && yaml_uncommented(value).ends_with([',', ']', '}']) {
            yaml_flow_names(value, &mut names);
        } else if is_yaml_block_header(value) {
            block = owner;
        } else {
            let scalar = yaml_quoted(value).map_or_else(|| yaml_uncommented(value), |q| q.0);
            push_name(scalar, &mut names);
        }
    }
    names.join("\n")
}

/// Keep `text` if it is one identifier.
fn push_name<'a>(text: &'a str, names: &mut Vec<&'a str>) {
    let text = text.trim();
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    if !text.is_empty() && text.chars().all(is_word) {
        names.push(text);
    }
}

/// The names in (a line of) a flow collection, `[A, B]` or `{a: B}`.
fn yaml_flow_names<'a>(text: &'a str, names: &mut Vec<&'a str>) {
    for piece in text.split([',', '[', ']', '{', '}', ':']) {
        let piece = yaml_without_properties(yaml_uncommented(piece).trim_start());
        push_name(piece.trim_matches([' ', '\t', '"', '\'']), names);
    }
}

/// How many flow brackets are open after `text`, given `depth` before it.
fn yaml_depth(depth: usize, text: &str) -> usize {
    text.chars().fold(depth, |depth, c| match c {
        '[' | '{' => depth + 1,
        ']' | '}' => depth.saturating_sub(1),
        _ => depth,
    })
}

/// `text` without its leading anchors (`&a`) and tags (`!t`).
fn yaml_without_properties(mut text: &str) -> &str {
    while text.starts_with(['&', '!']) {
        text = text
            .split_once(char::is_whitespace)
            .map_or("", |(_, rest)| rest.trim_start());
    }
    text
}

/// `text` up to a comment: a `#` at its start or after whitespace.
fn yaml_uncommented(text: &str) -> &str {
    let comment = text
        .match_indices('#')
        .find(|&(i, _)| i == 0 || text[..i].ends_with(char::is_whitespace));
    comment.map_or(text, |(i, _)| &text[..i]).trim_end()
}

/// The content of the quoted scalar `text` starts with and what follows it.
/// Without a closing quote the content is the rest of the line.
fn yaml_quoted(text: &str) -> Option<(&str, &str)> {
    let quote = text.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let body = text.strip_prefix(quote)?;
    let mut chars = body.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == '\\' && quote == '"' {
            chars.next();
        } else if c == quote {
            if quote == '\'' && chars.next_if(|&(_, c)| c == '\'').is_some() {
                continue; // `''` is a quote inside a single-quoted scalar
            }
            return Some((&body[..i], &body[i + quote.len_utf8()..]));
        }
    }
    Some((body, ""))
}

/// Split `key: value`; without a key, all of `text` is the value.
fn yaml_split_key(text: &str) -> (Option<&str>, &str) {
    if let Some((key, after)) = yaml_quoted(text) {
        return match after.trim_start().strip_prefix(':') {
            Some(value) => (Some(key), value.trim_start()),
            None => (None, text),
        };
    }
    let colon = text
        .match_indices(':')
        .map(|(i, _)| (&text[..i], &text[i + 1..]))
        .find(|(_, value)| value.is_empty() || value.starts_with(char::is_whitespace));
    match colon {
        Some((key, value)) if yaml_uncommented(key) == key.trim_end() => {
            (Some(key), value.trim_start())
        }
        _ => (None, text),
    }
}

/// Whether `value` starts a block scalar: `|` or `>`, with indicators (`>-`).
fn is_yaml_block_header(value: &str) -> bool {
    yaml_uncommented(value)
        .strip_prefix(['|', '>'])
        .is_some_and(|rest| rest.chars().all(|c| matches!(c, '+' | '-' | '0'..='9')))
}

/// Whether each of `files` keeps its syntax trees: in input order, every
/// file in a supported language whose four versions still fit in `budget`
/// bytes of source text beside the files kept before it.
fn kept_trees(files: &[FileVersions], budget: usize) -> Vec<bool> {
    let mut left = budget;
    files
        .iter()
        .map(|f| {
            if Language::from_path(Path::new(f.path)).is_none() {
                return false;
            }
            let bytes = [f.base, f.ours, f.theirs, f.merged]
                .iter()
                .fold(0usize, |sum, s| sum.saturating_add(s.len()));
            match left.checked_sub(bytes) {
                Some(rest) => {
                    left = rest;
                    true
                }
                None => false,
            }
        })
        .collect()
}

/// One file's analysis: `None` for an unsupported language, an oversized
/// version or a version that does not parse. Without `keep_trees` its
/// syntax trees are dropped here and parsed again on demand.
fn analyze_file<'a>(f: &FileVersions<'a>, keep_trees: bool) -> Option<FileAnalysis<'a>> {
    let lang = Language::from_path(Path::new(f.path))?;
    let mut a = analyze(lang, Some(f.path), [f.base, f.ours, f.theirs, f.merged])?;
    if !keep_trees {
        a.trees = Default::default();
        a.reparse = true;
    }
    Some(a)
}

/// One file's index in the merge and its [`analyze_file`].
type Analyzed<'a> = (usize, Option<FileAnalysis<'a>>);

/// [`analyze_file`] of each of `files`, in order, on up to `threads`
/// threads, keeping the trees of those `keep` says ([`kept_trees`]). Threads take the next file from a shared counter, so one huge
/// file does not hold up a fixed share of others; the calling thread works
/// too. If a thread cannot start, the others (at least the calling thread)
/// do its share; if one fails, every file is analyzed again on the calling
/// thread, so the result is always that of the serial loop.
fn analyze_files<'a>(
    files: &[FileVersions<'a>],
    keep: &[bool],
    threads: usize,
) -> Vec<Option<FileAnalysis<'a>>> {
    let analyze_at =
        |i: usize, f: &FileVersions<'a>| analyze_file(f, keep.get(i).copied().unwrap_or(false));
    let serial = || {
        let each = files.iter().enumerate();
        each.map(|(i, f)| analyze_at(i, f)).collect::<Vec<_>>()
    };
    if threads <= 1 || files.len() < 2 {
        return serial();
    }
    let next = AtomicUsize::new(0);
    let work = || {
        let mut done = Vec::new();
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some(f) = files.get(i) else { break done };
            done.push((i, analyze_at(i, f)));
        }
    };
    let work = &work;
    let kept = &Kept::here();
    let parts: Option<Vec<Vec<Analyzed<'a>>>> = std::thread::scope(|s| {
        let helpers: Vec<_> = (1..threads)
            .filter_map(|_| {
                std::thread::Builder::new()
                    .name("yonk-check".into())
                    .stack_size(THREAD_STACK_BYTES)
                    .spawn_scoped(s, || kept.with(work))
                    .ok()
            })
            .collect();
        let mut parts = vec![Some(work())];
        // Join every helper (none left for the scope to re-raise) before
        // looking at the results.
        parts.extend(helpers.into_iter().map(|h| h.join().ok()));
        parts.into_iter().collect()
    });
    let Some(parts) = parts else {
        return serial();
    };
    let mut out: Vec<Option<FileAnalysis<'a>>> = Vec::with_capacity(files.len());
    out.resize_with(files.len(), || None);
    for (i, a) in parts.into_iter().flatten() {
        out[i] = a;
    }
    out
}

/// What the checks know beyond the merge's own files.
#[derive(Default)]
struct Context<'a> {
    /// The Go modules whose `go.mod` is in the merge or the repository
    /// (see [`arity::go_modules`]).
    go_modules: arity::GoModules<'a>,
    /// Unchanged Python modules read from the repository, by path, that
    /// decorators of the merge are imported from.
    py_modules: &'a [(&'a str, &'a str)],
    /// Report a name rebound to a global ([`broken_imports`]).
    rebound_imports: bool,
    /// The files the merge did not change, if there is a repository.
    repo: Option<&'a dyn RepoFiles>,
    /// The path of every file of the merge, also of those not analyzed.
    changed: HashSet<&'a str>,
    /// Files of the merge that are too large to be analyzed, for the one check
    /// that can still read their types ([`keys_ecma`]).
    large: Vec<FileVersions<'a>>,
}

/// The `go.mod` paths that could hold the module of a Go file of the merge
/// (its directory and every directory above it) and are not themselves
/// files of the merge, sorted.
fn unchanged_go_mods(files: &[FileVersions]) -> Vec<String> {
    let in_merge: HashSet<&str> = files.iter().map(|f| f.path).collect();
    let mut dirs: BTreeSet<&str> = BTreeSet::new();
    for f in files.iter().filter(|f| f.path.ends_with(".go")) {
        let mut at = f.path;
        while let Some((dir, _)) = at.rsplit_once('/') {
            if !dirs.insert(dir) {
                break; // This directory and those above it are in already.
            }
            at = dir;
        }
        dirs.insert("");
    }
    dirs.into_iter()
        .map(|d| match d {
            "" => "go.mod".to_string(),
            d => format!("{d}/go.mod"),
        })
        .filter(|p| !in_merge.contains(p.as_str()))
        .collect()
}

const BASE: usize = 0;
const OURS: usize = 1;
const THEIRS: usize = 2;
const MERGED: usize = 3;

/// Everything the checks need from one file, parsed once per version.
struct FileAnalysis<'a> {
    path: Option<&'a str>,
    lang: Language,
    src: [&'a str; 4],
    /// Each version's entities: the caller's when it parsed that version
    /// (see [`check_parsed`]), else this analysis' own.
    entities: [Cow<'a, [Entity]>; 4],
    /// Definition count per entity name (without `#n`), per version.
    defs: [HashMap<String, usize>; 4],
    /// Plain names defined, per version (`Class.method` -> `method`).
    simple: [HashSet<String>; 4],
    /// Identifier counts, import bindings and Go members per version, filled
    /// on first use by [`refs`](Self::refs), [`imported`](Self::imported) and
    /// [`members`](Self::members) (`None` inside: no tree to scan).
    refs: [OnceCell<Option<Scan<'a>>>; 4],
    /// Each version's words, for [`mentions`](Self::mentions).
    words: [OnceCell<Arc<HashSet<&'a str>>>; 4],
    /// Syntax trees the entities were parsed from, kept for the scans. The
    /// checks read them through [`tree`](Self::tree), as they may be dropped
    /// (see `reparse`).
    trees: [Option<Cow<'a, Tree>>; 4],
    /// The trees were dropped to save memory: [`tree`](Self::tree) parses
    /// the version again.
    reparse: bool,
    /// Whether each version's tree has a syntax error, dropped or not.
    errors: [bool; 4],
    /// What each version of a C# file declares and uses, on first use by
    /// [`csharp`](Self::csharp).
    csharp: [OnceCell<Option<csharp::File<'a>>>; 4],
}

/// One version's syntax tree, kept or to be parsed again: what a check
/// holds across files instead of the tree itself.
#[derive(Debug, Clone, Copy)]
struct LazyTree<'t> {
    lang: Language,
    src: &'t str,
    kept: Option<&'t Tree>,
    reparse: bool,
}

impl<'t> LazyTree<'t> {
    /// The tree; `None` when there is none or it can't be parsed again,
    /// which makes the version unknown, never one without uses.
    fn get(&self) -> Option<TreeRef<'t>> {
        if let Some(tree) = self.kept {
            return Some(TreeRef::Kept(tree));
        }
        if !self.reparse {
            return None;
        }
        // Before the parse, so its own memory counts too.
        #[cfg(test)]
        let bytes = reparsed::Bytes::hold(self.src.len());
        let tree = parse_with_tree(self.lang, self.src).ok()?.tree;
        Some(TreeRef::Reparsed {
            tree,
            #[cfg(test)]
            _bytes: bytes,
        })
    }
}

/// A syntax tree from [`FileAnalysis::tree`]. One parsed again is freed on
/// drop, so hold it for one file at a time.
enum TreeRef<'t> {
    Kept(&'t Tree),
    Reparsed {
        tree: Tree,
        #[cfg(test)]
        _bytes: reparsed::Bytes,
    },
}

impl std::ops::Deref for TreeRef<'_> {
    type Target = Tree;

    fn deref(&self) -> &Tree {
        match self {
            TreeRef::Kept(tree) => tree,
            TreeRef::Reparsed { tree, .. } => tree,
        }
    }
}

/// Test-only: the source bytes of the re-parsed trees alive on this thread.
#[cfg(test)]
mod reparsed {
    use std::cell::Cell;

    thread_local! {
        static LIVE: Cell<usize> = const { Cell::new(0) };
        static PEAK: Cell<usize> = const { Cell::new(0) };
    }

    /// Counts its bytes as live until dropped.
    pub(super) struct Bytes(usize);

    impl Bytes {
        pub(super) fn hold(bytes: usize) -> Self {
            let live = LIVE.get() + bytes;
            LIVE.set(live);
            PEAK.set(PEAK.get().max(live));
            Bytes(bytes)
        }
    }

    impl Drop for Bytes {
        fn drop(&mut self) {
            LIVE.set(LIVE.get() - self.0);
        }
    }

    /// The most bytes alive at once while `f` runs.
    pub(super) fn peak_of(f: impl FnOnce()) -> usize {
        PEAK.set(LIVE.get());
        f();
        PEAK.get()
    }
}

/// One version's identifier scan.
#[derive(Debug)]
struct Scan<'a> {
    /// Identifier counts by name.
    counts: HashMap<&'a str, usize>,
    /// Counts of bare uses only ([`bare_use`]): no member or key names.
    bare: HashMap<&'a str, usize>,
    /// Go: packages of qualified types (`codec.T`), by name, which `counts`
    /// and `bare` leave out. Such a name is always an import, never a
    /// definition, so only [`broken_imports`] reads this (bead yonk-mofj4).
    packages: HashMap<&'a str, usize>,
    /// Names its imports bind (file-scoped).
    imported: HashSet<&'a str>,
    /// Members it declares that are not entities: Go struct fields and
    /// interface methods.
    members: HashSet<&'a str>,
}

impl<'a> FileAnalysis<'a> {
    /// Version `v`'s syntax tree, parsed again if it was dropped. `None`
    /// makes the version unknown: report nothing from it.
    fn tree(&self, v: usize) -> Option<TreeRef<'_>> {
        self.lazy_tree(v).get()
    }

    /// Version `v`'s syntax tree, not parsed yet if it was dropped.
    fn lazy_tree(&self, v: usize) -> LazyTree<'_> {
        LazyTree {
            lang: self.lang,
            src: self.src[v],
            kept: self.trees[v].as_deref(),
            reparse: self.reparse,
        }
    }

    /// Whether version `v` has a syntax tree without errors, without
    /// parsing it again.
    fn tree_ok(&self, v: usize) -> bool {
        (self.trees[v].is_some() || self.reparse) && !self.errors[v]
    }

    /// [`mentions`] of version `v`'s text, for a check that asks about many
    /// names: the text is split into words once, not searched for each name
    /// (bead yonk-cv3kd). Versions with the same text share the words.
    fn mentions(&self, v: usize, name: &str) -> bool {
        if name.is_empty() || !name.chars().all(is_word) {
            return mentions(self.src[v], name);
        }
        self.words[v]
            .get_or_init(|| {
                (0..4)
                    .filter(|&u| u != v && self.src[u] == self.src[v])
                    .find_map(|u| self.words[u].get().cloned())
                    .unwrap_or_else(|| {
                        let words = self.src[v].split(|c| !is_word(c));
                        Arc::new(words.filter(|w| !w.is_empty()).collect())
                    })
            })
            .contains(name)
    }

    /// How often version `v` uses the identifier `name`, scanning its syntax
    /// tree on first call. `None` if the scan failed; the entity parse of the
    /// same text already succeeded, so that should not happen, but callers
    /// must then treat the file as unknown rather than as clean.
    fn refs(&self, v: usize, name: &str) -> Option<usize> {
        self.scan(v)
            .map(|s| s.counts.get(name).copied().unwrap_or(0))
    }

    /// How often version `v` uses `name` as a bare identifier
    /// ([`bare_use`]): `obj.name` or a key `name: 1` doesn't count. `None`
    /// if the scan failed.
    fn bare_refs(&self, v: usize, name: &str) -> Option<usize> {
        self.scan(v).map(|s| s.bare.get(name).copied().unwrap_or(0))
    }

    /// How often version `v` names `name` as the package of a qualified Go
    /// type (`name.T`), which [`refs`](Self::refs) and
    /// [`bare_refs`](Self::bare_refs) leave out. `None` if the scan failed.
    fn package_refs(&self, v: usize, name: &str) -> Option<usize> {
        self.scan(v)
            .map(|s| s.packages.get(name).copied().unwrap_or(0))
    }

    /// The Go struct fields and interface methods version `v` declares;
    /// `None` if the scan failed.
    fn members(&self, v: usize) -> Option<&HashSet<&'a str>> {
        self.scan(v).map(|s| &s.members)
    }

    /// Whether a Go type declaration (and so possibly a struct field or
    /// interface method) differs between any two of the four versions.
    fn types_changed(&self) -> bool {
        if self.lang != Language::Go {
            return false;
        }
        let texts = |v: usize| -> Vec<&'a str> {
            let src = self.src[v];
            let mut t: Vec<&str> = self.entities[v]
                .iter()
                .filter(|e| e.kind == EntityKind::Type)
                .filter_map(|e| src.get(e.span.clone()))
                .map(str::trim_end)
                .collect();
            t.sort_unstable();
            t
        };
        let merged = texts(MERGED);
        [BASE, OURS, THEIRS].into_iter().any(|v| texts(v) != merged)
    }

    /// The names version `v`'s imports bind; `None` if the scan failed.
    fn imported(&self, v: usize) -> Option<&HashSet<&'a str>> {
        self.scan(v).map(|s| &s.imported)
    }

    /// What version `v` of a C# file declares and uses; `None` without a tree.
    fn csharp(&self, v: usize) -> Option<&csharp::File<'a>> {
        self.csharp[v]
            .get_or_init(|| Some(csharp::read(&*self.tree(v)?, self.src[v])))
            .as_ref()
    }

    fn scan(&self, v: usize) -> Option<&Scan<'a>> {
        self.refs[v]
            .get_or_init(|| identifiers(self.lang, &*self.tree(v)?, self.src[v]))
            .as_ref()
    }

    /// Version `v`'s import statements, trimmed, in order: comparing them
    /// is a cheap test for "this side changed no import".
    fn import_texts(&self, v: usize) -> Vec<&'a str> {
        let src = self.src[v];
        self.entities[v]
            .iter()
            .filter(|e| e.kind == EntityKind::Import)
            .filter_map(|e| src.get(e.span.clone()))
            .map(str::trim)
            .collect()
    }
}

fn analyze<'a>(
    lang: Language,
    path: Option<&'a str>,
    src: [&'a str; 4],
) -> Option<FileAnalysis<'a>> {
    analyze_parsed(lang, path, src, [None, None, None, None])
}

/// [`analyze`], parsing only the versions `parsed` lacks.
fn analyze_parsed<'a>(
    lang: Language,
    path: Option<&'a str>,
    src: [&'a str; 4],
    parsed: [Option<&'a Parsed>; 4],
) -> Option<FileAnalysis<'a>> {
    if src.iter().any(|s| s.len() > MAX_FILE_BYTES) {
        return None;
    }
    let mut entities: [Cow<'a, [Entity]>; 4] = Default::default();
    let mut trees: [Option<Cow<'a, Tree>>; 4] = Default::default();
    for (v, s) in src.iter().enumerate() {
        match parsed[v] {
            Some(p) => {
                entities[v] = Cow::Borrowed(&p.entities);
                trees[v] = Some(Cow::Borrowed(&p.tree));
            }
            None => {
                let p = parse_with_tree(lang, s).ok()?;
                entities[v] = Cow::Owned(p.entities);
                trees[v] = Some(Cow::Owned(p.tree));
            }
        }
    }
    let errors = [BASE, OURS, THEIRS, MERGED].map(|v| {
        let tree = trees[v].as_deref();
        tree.map_or(true, |t| t.root_node().has_error())
    });
    let mut defs: [HashMap<String, usize>; 4] = Default::default();
    let mut simple: [HashSet<String>; 4] = Default::default();
    for v in 0..4 {
        for e in entities[v].iter().filter(|e| is_definition(e)) {
            let name = strip_dup_suffix(&e.name);
            *defs[v].entry(name.to_string()).or_insert(0) += 1;
            if let Some(s) = simple_name(name) {
                simple[v].insert(s.to_string());
            }
        }
    }
    Some(FileAnalysis {
        path,
        lang,
        src,
        entities,
        defs,
        simple,
        refs: Default::default(),
        words: Default::default(),
        trees,
        reparse: false,
        errors,
        csharp: Default::default(),
    })
}

fn is_definition(e: &Entity) -> bool {
    // A keyed statement (`exports.x = ...`, `describe('x', ...)`) defines no
    // symbol of its own.
    !matches!(
        e.kind,
        EntityKind::Interstitial | EntityKind::Import | EntityKind::Statement
    )
}

/// `foo#2` -> `foo` (the parser's suffix for repeated keys).
fn strip_dup_suffix(name: &str) -> &str {
    match name.rsplit_once('#') {
        Some((head, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => head,
        _ => name,
    }
}

/// The plain identifier an entity name binds: `Class.method` -> `method`,
/// `Class.get x` -> `x`, `Struct.field x` -> `x` (a Rust struct field),
/// `if TYPE_CHECKING/f` -> `f` (a definition nested in a top-level block).
/// A JavaScript private name keeps its `#` (`Class.#k` -> `#k`), as its uses
/// do: `k` is another member. `None` for names that are not identifiers.
fn simple_name(name: &str) -> Option<&str> {
    let last = name.rsplit(['.', '/']).next().unwrap_or(name);
    let last = last
        .strip_prefix("get ")
        .or_else(|| last.strip_prefix("set "))
        .or_else(|| last.strip_prefix("field "))
        .unwrap_or(last);
    let plain = last.strip_prefix('#').unwrap_or(last);
    let ident = !plain.is_empty()
        && last != "default"
        && !plain.starts_with(|c: char| c.is_ascii_digit())
        && plain
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '$');
    ident.then_some(last)
}

/// Walk `tree` (parsed from `src`): count its identifier nodes by name and
/// list the names its imports bind and the Go members it declares. `None` if
/// no pack is registered for `lang`.
fn identifiers<'a>(lang: Language, tree: &Tree, src: &'a str) -> Option<Scan<'a>> {
    let pack = lang.pack()?;
    let mut counts: HashMap<&str, usize> = HashMap::new();
    let mut bare: HashMap<&str, usize> = HashMap::new();
    let mut packages: HashMap<&str, usize> = HashMap::new();
    let mut imported = Vec::new();
    let mut members = HashSet::new();
    walk(tree, |node| {
        if pack.is_identifier(node.kind()) {
            if let Some(name) = src.get(node.byte_range()) {
                *counts.entry(name).or_insert(0) += 1;
                if bare_use(node) {
                    *bare.entry(name).or_insert(0) += 1;
                }
            }
        }
        // Not every `package_identifier`: the `package p` clause and an
        // import's alias are no uses.
        if lang == Language::Go && node.kind() == "qualified_type" {
            if let Some(name) = node
                .child_by_field_name("package")
                .and_then(|p| src.get(p.byte_range()))
            {
                *packages.entry(name).or_insert(0) += 1;
            }
        }
        imports::bindings(lang, node, src, &mut imported);
        if lang == Language::Go
            && matches!(
                node.kind(),
                "field_declaration" | "method_elem" | "method_spec"
            )
        {
            let mut c = node.walk();
            for name in node.children_by_field_name("name", &mut c) {
                if let Some(n) = src.get(name.byte_range()) {
                    members.insert(n);
                }
            }
        }
    });
    Some(Scan {
        counts,
        bare,
        packages,
        imported: imported.into_iter().collect(),
        members,
    })
}

/// Whether identifier `node` names something in scope (a bare use such as
/// `expect(..)`, `x: T`, a shorthand `{ b }`), rather than a member or key
/// of something else: a property or field name (`obj.b`, `{ b: 1 }`, a
/// method `b() {}`, Go's `x.B`), Python's attribute `obj.b` or keyword
/// argument `f(b=1)`, a Go literal key `T{B: 1}`, or a type inside a
/// namespace (`ns.B`).
fn bare_use(node: Node) -> bool {
    if matches!(
        node.kind(),
        "property_identifier" | "field_identifier" | "private_property_identifier"
    ) {
        return false;
    }
    let Some(parent) = node.parent() else {
        return true;
    };
    let field = |name: &str| parent.child_by_field_name(name) == Some(node);
    match parent.kind() {
        "attribute" => !field("attribute"),
        "keyword_argument" => !field("name"),
        "nested_type_identifier" => !field("name"),
        // Go's keyed composite literal `T{B: 1}`: a field name.
        "literal_element" => !parent.parent().is_some_and(|k| {
            k.kind() == "keyed_element" && k.child_by_field_name("key") == Some(parent)
        }),
        _ => true,
    }
}

/// Byte offsets of the bare uses ([`bare_use`]) in `tree` (parsed from
/// `src`) of each of `names`, with the name. `None` if no pack is
/// registered for `lang`.
pub(crate) fn bare_uses<'n>(
    lang: Language,
    tree: &Tree,
    src: &str,
    names: &[&'n str],
) -> Option<Vec<(&'n str, usize)>> {
    let pack = lang.pack()?;
    let mut out = Vec::new();
    walk(tree, |node| {
        if !pack.is_identifier(node.kind()) {
            return;
        }
        let Some(text) = src.get(node.byte_range()) else {
            return;
        };
        if let Some(n) = names.iter().find(|n| **n == text) {
            if bare_use(node) {
                out.push((*n, node.start_byte()));
            }
        }
    });
    Some(out)
}

/// Visit every node of `tree`, depth first. Iterative: deep trees must not
/// overflow the stack.
fn walk<'t>(tree: &'t Tree, mut visit: impl FnMut(Node<'t>)) {
    let mut cursor = tree.walk();
    loop {
        visit(cursor.node());
        if cursor.goto_first_child() || cursor.goto_next_sibling() {
            continue;
        }
        loop {
            if !cursor.goto_parent() {
                return;
            }
            if cursor.goto_next_sibling() {
                break;
            }
        }
    }
}

/// Byte offsets, in order, of every identifier node in `src` spelled `name`:
/// the same scan the broken-reference check counts with (plain, property,
/// field and type identifiers), so mentions inside comments and strings
/// don't count. `None` when `lang` has no tree-sitter grammar, `src` is over
/// [`MAX_FILE_BYTES`] or doesn't parse: callers fall back to a text scan.
pub fn identifier_offsets(lang: Language, src: &str, name: &str) -> Option<Vec<usize>> {
    if src.len() > MAX_FILE_BYTES {
        return None;
    }
    let pack = lang.pack()?;
    let parsed = parse_with_tree(lang, src).ok()?;
    let mut out = Vec::new();
    if name.is_empty() {
        return Some(out);
    }
    walk(&parsed.tree, |node| {
        if pack.is_identifier(node.kind()) && src.get(node.byte_range()) == Some(name) {
            out.push(node.start_byte());
        }
    });
    Some(out)
}

/// Run every check over the analyzed files. `opaque` holds the merged text
/// of files that could not be analyzed, prose excluded and YAML reduced to its
/// [`yaml_names`]; `context` what the checks may read beyond the merge (see
/// [`Context`]).
fn run<'a>(files: &[FileAnalysis<'a>], opaque: &[&str], context: &Context<'a>) -> Vec<Finding> {
    let mut out = Vec::new();
    broken_enum_members(files, opaque, &mut out);
    broken_references(files, opaque, &context.go_modules, &mut out);
    dropped_definitions(files, opaque, &context.go_modules, &mut out);
    privates_ecma::run(files, opaque, &mut out);
    for f in files {
        broken_imports(f, context.rebound_imports, &mut out);
        duplicate_definitions(f, &mut out);
        both_edited(f, &mut out);
    }
    go_cross_file_duplicates(files, &mut out);
    arity::arity_mismatches(files, &context.go_modules, context.py_modules, &mut out);
    fields::missing_fields(files, &mut out);
    locals_ecma::run(files, opaque, &mut out);
    const_ecma::run(files, opaque, &mut out);
    locals_python::run(files, opaque, &mut out);
    locals_go::run(files, opaque, &mut out);
    locals_rust::run(files, opaque, &mut out);
    mut_rust::run(files, opaque, &mut out);
    cases_ecma::run(files, opaque, &mut out);
    run_ecma(files, opaque, &mut out);
    run_go(files, opaque, &mut out);
    run_python(files, opaque, &mut out);
    run_rust(files, opaque, &mut out);
    kwargs_python::run(files, opaque, context.py_modules, &mut out);
    attrs_python::run(files, opaque, &mut out);
    dataclass_python::run(files, opaque, &mut out);
    keys_ecma::run(files, opaque, context, &mut out);
    async_ecma::run(files, &mut out);
    async_python::run(files, &mut out);
    member_kind_ecma::run(files, opaque, &mut out);
    impls_ecma::run(files, opaque, context.repo, &mut out);
    record_ecma::run(files, opaque, &mut out);
    impls_go::run(files, opaque, &context.go_modules, context.repo, &mut out);
    interface_method_go::run(files, opaque, &context.go_modules, &mut out);
    impls_rust::run(files, opaque, &mut out);
    private_mod_rust::run(files, opaque, context.repo, &mut out);
    visibility_rust::run(files, opaque, &mut out);
    unsafe_rust::run(files, opaque, &mut out);
    impls_java::run(files, opaque, &mut out);
    override_java::run(files, opaque, &mut out);
    visibility_java::run(files, opaque, &mut out);
    impls_python::run(files, opaque, &mut out);
    shape_python::run(files, opaque, &mut out);
    annotations_java::run(files, opaque, &mut out);
    async_iter_ecma::run(files, opaque, context.repo, &mut out);
    async_rust::run(files, opaque, &mut out);
    await_sync_python::run(files, opaque, context.repo, &mut out);
    commonjs::run(files, opaque, context.repo, &mut out);
    compare_go::run(files, opaque, context.repo, &mut out);
    const_fn_rust::run(files, opaque, context.repo, &mut out);
    dict_keys_python::run(files, opaque, &mut out);
    discriminants_rust::run(files, opaque, &mut out);
    dups_csharp::run(files, opaque, &mut out);
    dups_java::run(files, opaque, context.repo, &mut out);
    dups_test_go::run(files, opaque, &mut out);
    dyn_rust::run(files, opaque, context.repo, &mut out);
    enum_lookup_python::run(files, opaque, context.repo, &mut out);
    exhaustive_ecma::run(files, opaque, context.repo, &mut out);
    exhaustive_java::run(files, opaque, context.repo, &mut out);
    field_type_go::run(files, opaque, context.repo, &mut out);
    fields_use_rust::run(files, opaque, context.repo, &mut out);
    final_java::run(files, opaque, &mut out);
    func_value_go::run(files, opaque, context.repo, &mut out);
    generics_go::run(files, opaque, &context.go_modules, &mut out);
    generics_java::run(files, opaque, &mut out);
    generics_rust::run(files, opaque, &mut out);
    lambda_final_java::run(files, opaque, context.repo, &mut out);
    macro_args_rust::run(files, opaque, context.repo, &mut out);
    member_kind_go::run(files, opaque, &context.go_modules, &mut out);
    migrations_alembic::run(files, opaque, &mut out);
    migrations_django::run(files, opaque, &mut out);
    modifiers_java::run(files, opaque, &mut out);
    moved_item_rust::run(files, opaque, &mut out);
    namedtuple_python::run(files, opaque, context.repo, &mut out);
    nullable_ecma::run(files, opaque, context.repo, &mut out);
    object_args_ecma::run(files, opaque, &mut out);
    package_clause_go::run(files, opaque, &mut out);
    param_types_ecma::run(files, opaque, context.repo, &mut out);
    param_types_go::run(files, opaque, context.repo, &mut out);
    param_types_java::run(files, opaque, context.repo, &mut out);
    param_types_rust::run(files, opaque, context.repo, &mut out);
    patch_python::run(files, opaque, context.repo, &mut out);
    pick_ecma::run(files, opaque, context.repo, &mut out);
    readonly_ecma::run(files, opaque, &mut out);
    receiver_go::run_in(files, opaque, &context.go_modules, context.repo, &mut out);
    record_java::run(files, opaque, &mut out);
    reexport_dups_ecma::run(files, opaque, context.repo, &mut out);
    renamed_type_csharp::run(files, opaque, context.repo, &context.changed, &mut out);
    results_go::run(files, opaque, context.repo, &mut out);
    results_java::run(files, opaque, context.repo, &mut out);
    results_python::run(files, opaque, &mut out);
    results_rust::run(files, opaque, context.repo, &mut out);
    return_shape_ecma::run(files, opaque, context.repo, &mut out);
    shape_go::run(files, opaque, &context.go_modules, &mut out);
    static_ecma::run(files, opaque, &mut out);
    super_ecma::run(files, opaque, context.repo, &mut out);
    super_java::run(files, opaque, context.repo, &mut out);
    throws_java::run(files, opaque, &mut out);
    tuple_ecma::run(files, opaque, context.repo, &mut out);
    union_ecma::run(files, opaque, context.repo, &context.changed, &mut out);
    variant_kind_rust::run(files, opaque, &mut out);
    moved_import_ecma::run(files, opaque, context.repo, &mut out);
    moved_import_go::run(files, opaque, &context.go_modules, &mut out);
    // Last: it skips an import that another check reported.
    moved_import_python::run(files, opaque, &mut out);
    out.sort();
    out.dedup();
    out
}

// One function per language: add a new check to its language's function, in
// alphabetical order, so that two pull requests that each add one rarely
// touch the same line. Break the order only for a check that skips what
// another one reported, and say so.

/// The checks of TypeScript, JavaScript and JSX.
fn run_ecma(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    dups_ecma::run(files, opaque, out);
    dups_jsx::run(files, opaque, out);
    generics_ecma::run(files, opaque, out);
    new_ecma::run(files, out);
    props_jsx::run(files, out);
    type_only_ecma::run(files, out);
    visibility_ecma::run(files, out);
}

/// The checks of Go.
fn run_go(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    cases_go::run(files, opaque, out);
    dups_go::run(files, opaque, out);
    unused_import_go::run(files, opaque, out);
    unused_local_go::run(files, out);
}

/// The checks of Python.
fn run_python(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    context_python::run(files, opaque, out);
    dict_dups_python::run(files, opaque, out);
    dups_python::run(files, opaque, out);
    frozen_python::run(files, opaque, out);
    member_kind_python::run(files, opaque, out);
}

/// The checks of Rust.
fn run_rust(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    cases_rust::run(files, opaque, out);
    derives_rust::run(files, opaque, out);
    exhaustive_rust::run(files, opaque, out);
    field_dups_rust::run(files, opaque, out);
    pattern_rust::run(files, opaque, out);
}

/// Check 1: uses of a symbol that one side renamed or deleted. For a name
/// whose base definitions are all TypeScript enum members, only the uses that
/// may be of the member count ([`LostMember`]), and a file
/// [`broken_enum_members`] (which runs first) reported is not repeated.
///
/// Only files of a language family ([`family`]) that defined the name are
/// searched for uses: a deleted Go type `Number` breaks no `Number("3")` in
/// TypeScript. A definition left in any language still means it isn't gone.
///
/// Uses proven to be of something else than the deleted member or top-level
/// definition don't count ([`MemberFilter`]).
fn broken_references(
    files: &[FileAnalysis],
    opaque: &[&str],
    go_modules: &arity::GoModules,
    out: &mut Vec<Finding>,
) {
    let defined = |v: usize, name: &str| files.iter().any(|f| f.simple[v].contains(name));
    let base_names: BTreeSet<&str> = files
        .iter()
        .flat_map(|f| f.simple[BASE].iter().map(String::as_str))
        // Only the classes around a use declare a private name: see
        // `privates_ecma`.
        .filter(|name| !name.starts_with('#'))
        .collect();
    let base_enums: OnceCell<Vec<Option<TsEnums>>> = OnceCell::new();
    let merged_enums: OnceCell<Vec<Option<TsEnums>>> = OnceCell::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (x, y) = (side.version(), side.other().version());
        for &name in &base_names {
            let gone = !defined(x, name) && defined(y, name) && !defined(MERGED, name);
            if !gone || opaque.iter().any(|text| mentions(text, name)) {
                continue;
            }
            let families: HashSet<Language> = files
                .iter()
                .filter(|f| f.simple[y].contains(name))
                .map(|f| family(f.lang))
                .collect();
            let enums =
                base_enums.get_or_init(|| files.iter().map(|f| file_enums(f, BASE)).collect());
            let lost = if only_enum_members(files, enums, name) {
                let merged = merged_enums
                    .get_or_init(|| files.iter().map(|f| file_enums(f, MERGED)).collect());
                LostMember::new(files, enums, merged, name)
            } else {
                None
            };
            if lost.as_ref().is_some_and(|l| l.enums.is_empty()) {
                continue; // Every enum that had it still offers it.
            }
            // Identifier scans happen here, lazily. A file whose scan fails
            // is treated like an opaque one: its uses are unknown, so the
            // name is not reported anywhere rather than reported wrongly.
            let mut uses = Vec::with_capacity(files.len());
            for f in files {
                if !families.contains(&family(f.lang)) {
                    continue;
                }
                let refs = |v: usize| match &lost {
                    Some(l) => l.possible_uses(f, v),
                    None => f.refs(v, name),
                };
                match (refs(MERGED), refs(x)) {
                    (Some(merged), Some(removing)) => uses.push((f, merged, removing)),
                    _ => {
                        uses.clear();
                        break;
                    }
                }
            }
            let lacking = [x];
            let filter = MemberFilter::new(files, go_modules, name, &lacking);
            for (f, merged, removing) in uses {
                let reported = lost.is_some()
                    && out.iter().any(|o| {
                        o.kind == FindingKind::BrokenReference
                            && o.path.as_deref() == f.path
                            && o.symbol == name
                            && o.side == Some(side)
                    });
                let mut extra = merged.saturating_sub(removing);
                if lost.is_none() {
                    extra = filter.member_extra(f, extra);
                }
                if extra > 0 && !reported {
                    out.push(Finding {
                        path: f.path.map(str::to_string),
                        kind: FindingKind::BrokenReference,
                        symbol: name.to_string(),
                        side: Some(side),
                        message: format!(
                            "`{name}` was renamed or deleted by {}, but {} added {extra} \
                             use{} of it that the merge kept",
                            side.name(),
                            side.other().name(),
                            if extra == 1 { "" } else { "s" },
                        ),
                    });
                }
            }
        }
    }
}

/// Tells the uses of a deleted `name` from uses of other things with that
/// name, which the counts of [`broken_references`] and
/// [`dropped_definitions`] mix: for a member (a method or field) bead
/// yonk-z9wn5.22, for a top-level definition bead yonk-1lp83.36. A name that
/// was both is not filtered. It only ever lowers a count, and only for uses it
/// can prove to be of something else, or, in Go, whose owner is unknown while
/// another struct in reach has a field of that name (bead yonk-1lp83.411).
struct MemberFilter<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    go_modules: &'f arity::GoModules<'f>,
    name: &'f str,
    /// The versions without the definition, whose uses are the baseline.
    lacking: &'f [usize],
    /// [`only_members`], when first needed.
    only_members: OnceCell<bool>,
    /// [`only_top_level`], when first needed.
    only_top_level: OnceCell<bool>,
    /// [`go_holders`](Self::go_holders), when first needed.
    holders: OnceCell<Vec<GoHolder<'a>>>,
    /// [`go_losers`](Self::go_losers), when first needed.
    losers: OnceCell<HashSet<(Option<&'a str>, &'f str)>>,
}

impl<'f, 'a> MemberFilter<'f, 'a> {
    fn new(
        files: &'f [FileAnalysis<'a>],
        go_modules: &'f arity::GoModules<'f>,
        name: &'f str,
        lacking: &'f [usize],
    ) -> Self {
        Self {
            files,
            go_modules,
            name,
            lacking,
            only_members: OnceCell::new(),
            only_top_level: OnceCell::new(),
            holders: OnceCell::new(),
            losers: OnceCell::new(),
        }
    }

    /// How many of the `raw` uses that the merged `f` has more than each of
    /// the versions [`lacking`](Self::lacking) the definition may be of it. 0
    /// if that is unknown (no tree).
    fn member_extra(&self, f: &FileAnalysis<'a>, raw: usize) -> usize {
        if raw == 0 {
            return raw;
        }
        if csharp::is_csharp(f.lang) {
            // Every use counts as one of something else unless proven.
            return raw.min(csharp::lost_uses(self.files, f, self.name, self.lacking));
        }
        let members = *self
            .only_members
            .get_or_init(|| only_members(self.files, self.name));
        let top_level = || {
            *self
                .only_top_level
                .get_or_init(|| only_top_level(self.files, self.name))
        };
        if !members && !top_level() {
            return raw;
        }
        let own = |v: usize| {
            let other = if members {
                self.other_uses(f, v)?
            } else {
                foreign_uses(self.files, f, v, self.name)?
            };
            Some(f.refs(v, self.name)?.saturating_sub(other))
        };
        let mut before = Some(0);
        for &v in self.lacking {
            before = before.zip(own(v)).map(|(a, b)| a.max(b));
        }
        // At most `raw`: the other uses a side dropped make no finding.
        own(MERGED)
            .zip(before)
            .map_or(0, |(merged, before)| raw.min(merged.saturating_sub(before)))
    }

    /// How many uses of the name in version `v` of `f` are proven not to be
    /// of a member; `None` without a tree.
    fn other_uses(&self, f: &FileAnalysis, v: usize) -> Option<usize> {
        match f.lang {
            Language::Go => self.go_other_uses(f, v),
            Language::TypeScript | Language::Tsx | Language::JavaScript => {
                let imported = f.imported(v)?.contains(self.name);
                Some(ecma_other_uses(&*f.tree(v)?, f.src[v], self.name, imported))
            }
            _ if f.lang.name() == "java" => foreign_java::foreign_uses(self.files, f, v, self.name),
            _ => Some(0),
        }
    }

    fn go_other_uses(&self, f: &FileAnalysis, v: usize) -> Option<usize> {
        // The tree is freed before `go_reach` opens those of other files.
        let (scan, mut other, open) = {
            let tree = f.tree(v)?;
            let (other, open) = go_member_uses(&tree, f.src[v], self.name);
            (GoUses::new(&tree, f.src[v], self.name), other, open)
        };
        let dir = |f: &FileAnalysis<'a>| f.path.map(go_dir);
        // The merge may have the package: its types may have the member.
        let foreign = |package: &str| {
            scan.imports.get(package).is_some_and(|path| {
                !self
                    .files
                    .iter()
                    .filter(|f| f.lang == Language::Go)
                    .filter_map(dir)
                    .any(|d| go_dir_may_be(path, d, &self.go_modules[v]))
            })
        };
        // Go forbids an import and a package-level name to be the same, but
        // an import's name can be a wrong guess from its path.
        let package_level = |name: &str| {
            f.defs[v].contains_key(name)
                || f.path.is_some()
                    && self.files.iter().any(|g| {
                        g.lang == Language::Go
                            && g.path.map(go_dir) == f.path.map(go_dir)
                            && g.defs[v].contains_key(name)
                    })
        };
        let other_package = |package: &str, ty: &str| {
            let modules = &self.go_modules[v];
            foreign(package)
                || scan
                    .imports
                    .get(package)
                    .is_some_and(|path| self.go_owned_in_other_package(path, ty, modules))
        };
        let imports = OnceCell::new();
        for GoUse {
            at,
            function,
            called,
            of,
        } in open
        {
            let of = match of {
                GoOwner::Operand(operand) => {
                    let innermost = scan.bindings.get(operand).and_then(|all| {
                        all.iter()
                            .filter(|b| b.range.contains(&at))
                            .max_by_key(|b| b.range.start)
                    });
                    match innermost {
                        Some(b) => b.of,
                        None if scan.imports.contains_key(operand) && !package_level(operand) => {
                            other += 1;
                            continue;
                        }
                        None => GoOwner::Unknown,
                    }
                }
                of => of,
            };
            let reach = || self.go_reach(f, function, called, &imports);
            let is_other = match of {
                GoOwner::Package(package, ty) => other_package(package, ty),
                GoOwner::Type(ty) => self
                    .go_owned_by_other(f, function, ty)
                    .unwrap_or_else(reach),
                GoOwner::Operand(_) | GoOwner::Unknown => reach(),
            };
            other += usize::from(is_other);
        }
        // No member is a type: `pkg.Name` in a type is the package's.
        let types = scan.types.iter().filter(|p| scan.imports.contains_key(*p));
        Some(other + types.count())
    }

    /// Whether a member of the plain type `ty`, named in `function` of `f`,
    /// is another one than the deleted; `None` if that is unknown.
    fn go_owned_by_other(
        &self,
        f: &FileAnalysis,
        function: Option<GoFunction>,
        ty: &str,
    ) -> Option<bool> {
        let has_own = self
            .go_holders()
            .iter()
            .any(|h| h.ty == Some(ty) && h.in_scope(f, function));
        if has_own {
            return Some(true);
        }
        let lost = |(dir, t): &(Option<&str>, &str)| *t == ty && *dir == f.path.map(go_dir);
        self.go_losers().iter().any(lost).then_some(false)
    }

    /// Whether the type `ty` of the imported package `path` has a field of the
    /// name of its own, and no type that may be the same one lost the member.
    fn go_owned_in_other_package(&self, path: &str, ty: &str, modules: &[(&str, &str)]) -> bool {
        let own: Vec<&str> = self
            .go_holders()
            .iter()
            .filter(|h| h.ty == Some(ty) && h.function.is_none())
            .filter_map(|h| h.path.map(go_dir))
            .filter(|dir| go_dir_may_be(path, dir, modules))
            .collect();
        !own.is_empty()
            && !self.go_losers().iter().any(|(dir, t)| {
                *t == ty
                    && dir.is_some_and(|d| go_dir_may_be(path, d, modules) && !own.contains(&d))
            })
    }

    /// Whether a struct that a value of unknown type in `function` of `f` may
    /// well have has a field of the name. `called`: `x.name()`, which only a
    /// function in a field allows. `imports` caches the paths `f` imports.
    fn go_reach(
        &self,
        f: &FileAnalysis,
        function: Option<GoFunction>,
        called: bool,
        imports: &OnceCell<Vec<String>>,
    ) -> bool {
        let exported = self.name.starts_with(char::is_uppercase);
        self.go_holders().iter().any(|h| {
            if called && !h.callable {
                return false;
            }
            h.in_scope(f, function)
                || exported
                    && h.function.is_none()
                    && h.path.map(go_dir).is_some_and(|dir| {
                        imports
                            .get_or_init(|| self.go_import_paths(f))
                            .iter()
                            .any(|path| go_dir_may_be(path, dir, &self.go_modules[MERGED]))
                    })
        })
    }

    /// The versions that tell what else has the name: never one that still
    /// has the deleted definition. The same for the uses of every version,
    /// or a use both have could count in one only and hide a new one.
    fn evidence(&self) -> impl Iterator<Item = usize> + '_ {
        std::iter::once(MERGED).chain(self.lacking.iter().copied())
    }

    /// Every struct field of the name.
    fn go_holders(&self) -> &[GoHolder<'a>] {
        self.holders.get_or_init(|| {
            let mut out = Vec::new();
            for f in self.files.iter().filter(|f| f.lang == Language::Go) {
                for v in self.evidence() {
                    let src: &'a str = f.src[v];
                    let same = v != MERGED && src == f.src[MERGED];
                    if same || !src.contains(self.name) || !f.tree_ok(v) {
                        continue;
                    }
                    if let Some(tree) = f.tree(v) {
                        go_fields(&tree, src, self.name, f.path, &mut out);
                    }
                }
            }
            out
        })
    }

    /// The types, with their directories, that had the deleted member.
    fn go_losers(&self) -> &HashSet<(Option<&'a str>, &'f str)> {
        self.losers.get_or_init(|| {
            let mut out = HashSet::new();
            for f in self.files.iter().filter(|f| f.lang == Language::Go) {
                for e in f.entities[..MERGED].iter().flat_map(|all| all.iter()) {
                    if let Some((ty, member)) = strip_dup_suffix(&e.name).rsplit_once('.') {
                        if member == self.name && is_definition(e) {
                            out.insert((f.path.map(go_dir), ty));
                        }
                    }
                }
            }
            out
        })
    }

    /// The paths `f` imports in any version of the [`evidence`](Self::evidence).
    fn go_import_paths(&self, f: &FileAnalysis) -> Vec<String> {
        let mut out = Vec::new();
        for v in self.evidence() {
            let Some(tree) = f.tree(v) else { continue };
            walk(&tree, |node| {
                if node.kind() == "import_spec" {
                    if let Some(path) = node_field(node, "path", f.src[v]) {
                        out.push(path.trim_matches(|c| c == '"' || c == '`').to_string());
                    }
                }
            });
        }
        out
    }
}

/// A top-level Go function: its receiver's type (`""` without) and its name.
type GoFunction<'a> = (&'a str, &'a str);

/// A Go struct field of the name a [`MemberFilter`] looks for.
struct GoHolder<'a> {
    path: Option<&'a str>,
    /// The function whose body declares the struct; `None` at package level.
    function: Option<GoFunction<'a>>,
    /// The type's name, if a declaration names the struct itself.
    ty: Option<&'a str>,
    /// The field is a function.
    callable: bool,
}

impl GoHolder<'_> {
    /// Whether `function` of `f` can name the struct unqualified.
    fn in_scope(&self, f: &FileAnalysis, function: Option<GoFunction>) -> bool {
        match self.function {
            Some(own) => self.path == f.path && function == Some(own),
            None => self.path.map(go_dir) == f.path.map(go_dir),
        }
    }
}

/// Add the struct fields called `name` in a file to `out`.
fn go_fields<'a>(
    tree: &Tree,
    src: &'a str,
    name: &str,
    path: Option<&'a str>,
    out: &mut Vec<GoHolder<'a>>,
) {
    let mut around: Vec<Node> = Vec::new();
    walk(tree, |node| {
        go_enter(&mut around, node);
        if node.kind() != "field_declaration" {
            return;
        }
        let mut c = node.walk();
        let named = node
            .children_by_field_name("name", &mut c)
            .any(|n| src.get(n.byte_range()) == Some(name));
        if !named {
            return;
        }
        // The field, its list, the struct, and what holds that.
        let ty = go_up(&around, 3)
            .filter(|p| matches!(p.kind(), "type_spec" | "type_alias"))
            .and_then(|p| node_field(p, "name", src));
        out.push(GoHolder {
            path,
            function: go_function(&around, node.start_byte(), src),
            ty,
            callable: node
                .child_by_field_name("type")
                .is_some_and(|t| t.kind() == "function_type"),
        });
    });
}

/// Keep `around` the named nodes around the walk's `node`, and `node` if it is
/// named, the innermost last. Cheaper than [`Node::parent`], which starts at
/// the root.
fn go_enter<'t>(around: &mut Vec<Node<'t>>, node: Node<'t>) {
    while around
        .last()
        .is_some_and(|n| n.end_byte() <= node.start_byte())
    {
        around.pop();
    }
    if node.is_named() {
        around.push(node);
    }
}

/// The `n`th last of the nodes `around`.
fn go_up<'t>(around: &[Node<'t>], n: usize) -> Option<Node<'t>> {
    around.iter().rev().nth(n).copied()
}

/// The top-level function whose body holds the offset `at`.
fn go_function<'a>(around: &[Node], at: usize, src: &'a str) -> Option<GoFunction<'a>> {
    let function = around
        .iter()
        .find(|n| matches!(n.kind(), "function_declaration" | "method_declaration"))?;
    let body = function.child_by_field_name("body")?;
    if !body.byte_range().contains(&at) {
        return None;
    }
    let receiver = function
        .child_by_field_name("receiver")
        .and_then(|r| r.named_child(0))
        .and_then(|p| node_field(p, "type", src));
    Some((receiver.unwrap_or(""), node_field(*function, "name", src)?))
}

/// What tells the struct that a use of a member is of.
#[derive(Debug, Clone, Copy, PartialEq)]
enum GoOwner<'a> {
    /// `x.name`: `x`.
    Operand(&'a str),
    /// Of the type `pkg.T`: `pkg` and `T`.
    Package(&'a str, &'a str),
    /// Of the type `T`.
    Type(&'a str),
    Unknown,
}

/// A use of a name that may be of a member.
struct GoUse<'a> {
    at: usize,
    /// The top-level function it is in the body of.
    function: Option<GoFunction<'a>>,
    /// `x.name()`.
    called: bool,
    of: GoOwner<'a>,
}

/// The identifiers `name` of a Go file that only members can be behind: how
/// many are proven not to be a use of one, and those whose owner decides. The
/// rest, such as the name of an interface's method, is in neither.
fn go_member_uses<'a>(tree: &Tree, src: &'a str, name: &str) -> (usize, Vec<GoUse<'a>>) {
    let mut other = 0;
    let mut open = Vec::new();
    if !src.contains(name) {
        return (other, open);
    }
    let mut around: Vec<Node> = Vec::new();
    walk(tree, |node| {
        go_enter(&mut around, node);
        let kind = node.kind();
        if !matches!(kind, "identifier" | "field_identifier")
            || src.get(node.byte_range()) != Some(name)
        {
            return;
        }
        let at = node.start_byte();
        let parent = go_up(&around, 1);
        let mut called = false;
        let of = match (kind, parent.map_or("", |p| p.kind())) {
            ("field_identifier", "field_declaration") => {
                other += 1;
                return;
            }
            ("field_identifier", "selector_expression") => {
                called = go_up(&around, 2).is_some_and(|c| {
                    c.kind() == "call_expression" && c.child_by_field_name("function") == parent
                });
                parent
                    .and_then(|p| p.child_by_field_name("operand"))
                    .filter(|o| o.kind() == "identifier")
                    .and_then(|o| src.get(o.byte_range()))
                    .map_or(GoOwner::Unknown, GoOwner::Operand)
            }
            ("identifier", parent_kind) => {
                let key = parent_kind == "literal_element"
                    && go_up(&around, 2).is_some_and(|e| {
                        e.kind() == "keyed_element" && e.child_by_field_name("key") == parent
                    });
                let ty = key.then(|| go_literal_type(&around, 3));
                match ty.map(|t| t.map(|t| (t.kind(), t))) {
                    // A bare name is no member, nor is the key of a map or
                    // an array. An anonymous struct has fields of its own.
                    None
                    | Some(Some((
                        "struct_type"
                        | "map_type"
                        | "slice_type"
                        | "array_type"
                        | "implicit_length_array_type",
                        _,
                    ))) => {
                        other += 1;
                        return;
                    }
                    Some(Some((_, t))) => go_type_owner(t, src),
                    Some(None) => GoOwner::Unknown,
                }
            }
            _ => return,
        };
        open.push(GoUse {
            at,
            function: go_function(&around, at, src),
            called,
            of,
        });
    });
    (other, open)
}

/// The type of the literal whose `literal_value` is the `n`th last of the
/// nodes `around`, also if it is elided, as in `[]T{{..}}`. `None` if unknown.
fn go_literal_type<'t>(around: &[Node<'t>], n: usize) -> Option<Node<'t>> {
    let mut nodes = around.iter().rev().skip(n).copied();
    if nodes.next()?.kind() != "literal_value" {
        return None;
    }
    // For each literal around it, the innermost first: whether it is a key.
    let mut keys = Vec::new();
    let mut ty = loop {
        let node = nodes.next()?;
        if node.kind() == "composite_literal" {
            break go_plain_type(node.child_by_field_name("type")?)?;
        }
        if node.kind() != "literal_element" {
            return None;
        }
        let mut outer = nodes.next()?;
        let mut key = false;
        if outer.kind() == "keyed_element" {
            key = outer.child_by_field_name("key") == Some(node);
            outer = nodes.next()?;
        }
        if outer.kind() != "literal_value" {
            return None;
        }
        keys.push(key);
    };
    for key in keys.into_iter().rev() {
        let part = match (ty.kind(), key) {
            ("slice_type" | "array_type" | "implicit_length_array_type", false) => "element",
            ("map_type", true) => "key",
            ("map_type", false) => "value",
            _ => return None,
        };
        ty = go_plain_type(ty.child_by_field_name(part)?)?;
    }
    Some(ty)
}

/// `T` of `*T`, `(T)` and `T[int]`.
fn go_plain_type(mut ty: Node) -> Option<Node> {
    loop {
        ty = match ty.kind() {
            "pointer_type" | "parenthesized_type" => ty.named_child(0)?,
            "generic_type" => ty.child_by_field_name("type")?,
            _ => return Some(ty),
        };
    }
}

/// The directory of a repository-relative path, `""` at the root.
fn go_dir(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// Whether every definition of `name` in the inputs is a member of
/// something (`T.run`, `T.field x`), so no bare or package-qualified use can
/// be of it. False when unsure.
fn only_members(files: &[FileAnalysis], name: &str) -> bool {
    files.iter().all(|f| {
        [BASE, OURS, THEIRS].into_iter().all(|v| {
            let members = f.entities[v]
                .iter()
                .filter(|e| is_definition(e))
                .map(|e| strip_dup_suffix(&e.name))
                .filter(|n| simple_name(n) == Some(name))
                .all(|n| {
                    n.rfind(['.', '/'])
                        .is_some_and(|i| n.as_bytes().get(i) == Some(&b'.'))
                });
            members
                && (!f.src[v].contains(name)
                    || f.tree(v)
                        .is_some_and(|t| !declared_in_group(&t, f.src[v], name)))
        })
    })
}

/// Whether the inputs define `name`, and only at the top level (or in a block
/// there), so no use of a member can be of it. False when unsure.
fn only_top_level(files: &[FileAnalysis], name: &str) -> bool {
    let mut defined = false;
    for f in files {
        for v in [BASE, OURS, THEIRS] {
            if f.simple[v].contains(name) {
                defined = true;
                let member = f.entities[v]
                    .iter()
                    .filter(|e| is_definition(e))
                    .map(|e| strip_dup_suffix(&e.name))
                    .filter(|n| simple_name(n) == Some(name))
                    .any(|n| {
                        n.rfind(['.', '/'])
                            .is_some_and(|i| n.as_bytes().get(i) == Some(&b'.'))
                    });
                if member {
                    return false;
                }
            }
        }
        // Go's fields and interface methods are no entities.
        if f.lang == Language::Go && !foreign_go::members_kept(f, name) {
            return false;
        }
    }
    defined
}

/// How many uses of `name`, which only top-level definitions had, are proven
/// in version `v` of `f` to be of something else; `None` without a tree. Each
/// language has its own module; what one doesn't know is a use.
fn foreign_uses(files: &[FileAnalysis], f: &FileAnalysis, v: usize, name: &str) -> Option<usize> {
    match f.lang.name() {
        "typescript" | "tsx" | "javascript" => foreign_ecma::foreign_uses(files, f, v, name),
        "python" => foreign_python::foreign_uses(files, f, v, name),
        "go" => foreign_go::foreign_uses(files, f, v, name),
        "rust" => foreign_rust::foreign_uses(files, f, v, name),
        "java" => foreign_java::foreign_uses(files, f, v, name),
        _ => Some(0),
    }
}

/// Whether a top-level Go, TypeScript or JavaScript declaration of several
/// names (`const ( A = 1; B = 2 )`, `const a = 1, b = 2`, `export { x as b }`)
/// declares `name`: its entity has the first name only.
fn declared_in_group(tree: &Tree, src: &str, name: &str) -> bool {
    let is_name = |n: Node| src.get(n.byte_range()) == Some(name);
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        let mut c = node.walk();
        match node.kind() {
            "source_file"
            | "program"
            | "const_declaration"
            | "var_declaration"
            | "var_spec_list"
            | "type_declaration"
            | "export_statement"
            | "export_clause"
            | "ambient_declaration"
            | "lexical_declaration"
            | "variable_declaration" => stack.extend(node.named_children(&mut c)),
            "const_spec" | "var_spec" | "type_spec" | "type_alias" => {
                if node.children_by_field_name("name", &mut c).any(is_name) {
                    return true;
                }
            }
            "export_specifier" => {
                let exported = node
                    .child_by_field_name("alias")
                    .or_else(|| node.child_by_field_name("name"));
                if exported.is_some_and(is_name) {
                    return true;
                }
            }
            "variable_declarator" => {
                let pattern = node.child_by_field_name("name");
                if pattern.is_some_and(|p| pattern_binds(p, src, name)) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// Whether the Go import path `path` may be the package in `dir`, a
/// directory of the merge. `modules` are the known modules as (directory,
/// module path). One that holds `dir` decides it, else the end of the path.
fn go_dir_may_be(path: &str, dir: &str, modules: &[(&str, &str)]) -> bool {
    /// `text` after `prefix` and a `/`; all of it for an empty prefix.
    fn below<'t>(text: &'t str, prefix: &str) -> Option<&'t str> {
        if prefix.is_empty() {
            return Some(text);
        }
        let rest = text.strip_prefix(prefix)?;
        if rest.is_empty() {
            return Some(rest);
        }
        rest.strip_prefix('/')
    }
    /// Whether `text` is `end` or ends in `/` and `end`.
    fn ends_in(text: &str, end: &str) -> bool {
        text.strip_suffix(end)
            .is_some_and(|head| head.is_empty() || head.ends_with('/'))
    }
    let has_host = path.split('/').next().is_some_and(|p| p.contains('.'));
    // `vendor/k8s.io/api`, `staging/src/k8s.io/api`.
    if has_host && ends_in(dir, path) {
        return true;
    }
    let holding = modules
        .iter()
        .filter_map(|(at, module)| Some((at.len(), module, below(dir, at)?)))
        .max_by_key(|(len, ..)| *len);
    match holding {
        Some((_, module, rest)) => below(path, module) == Some(rest),
        None if dir.is_empty() => path.contains('.'),
        None => ends_in(path, dir),
    }
}

/// A Go name bound other than by an import.
struct GoBinding<'a> {
    /// Where the name is visible.
    range: Range<usize>,
    /// Its type, when it is declared with the type `T`, `*T` or `T[..]`, or
    /// with a value `T{..}`, `&T{..}` or `new(T)`; `T` may be `pkg.T`.
    of: GoOwner<'a>,
}

/// The qualified uses of one name in a Go file, and what the file binds.
#[derive(Default)]
struct GoUses<'a> {
    /// Import paths by local name.
    imports: HashMap<&'a str, &'a str>,
    bindings: HashMap<&'a str, Vec<GoBinding<'a>>>,
    /// `pkg.name` in a type: `pkg`.
    types: Vec<&'a str>,
}

impl<'a> GoUses<'a> {
    fn new(tree: &Tree, src: &'a str, name: &str) -> Self {
        let mut out = Self::default();
        // Ends of the scopes around the node, the innermost last.
        let mut scopes: Vec<usize> = Vec::new();
        walk(tree, |node| {
            while scopes.last().is_some_and(|end| *end <= node.start_byte()) {
                scopes.pop();
            }
            // From the end of a declaration to the end of its scope; a
            // package-level name is visible in the whole file.
            let after = || match scopes.last() {
                Some(end) => node.end_byte()..*end,
                None => 0..src.len(),
            };
            match node.kind() {
                "block"
                | "for_statement"
                | "if_statement"
                | "expression_switch_statement"
                | "select_statement"
                | "expression_case"
                | "type_case"
                | "communication_case"
                | "default_case" => scopes.push(node.end_byte()),
                "type_switch_statement" => {
                    scopes.push(node.end_byte());
                    if let (Some(alias), Some(value)) = (
                        node.child_by_field_name("alias"),
                        node.child_by_field_name("value"),
                    ) {
                        out.bind_list(alias, src, value.end_byte()..node.end_byte());
                    }
                }
                "function_declaration" | "method_declaration" | "func_literal" => {
                    let Some(body) = node.child_by_field_name("body") else {
                        return;
                    };
                    for field in ["receiver", "parameters", "result"] {
                        let Some(list) = node
                            .child_by_field_name(field)
                            .filter(|l| l.kind() == "parameter_list")
                        else {
                            continue;
                        };
                        let mut c = list.walk();
                        for p in list.named_children(&mut c) {
                            out.bind_names(p, src, body.byte_range());
                        }
                    }
                }
                "var_spec" | "const_spec" | "type_spec" | "type_alias" => {
                    out.bind_names(node, src, after());
                }
                "short_var_declaration" | "range_clause" | "receive_statement" => {
                    // `range` and a receive can also assign with a plain `=`.
                    let mut c = node.walk();
                    if node.children(&mut c).any(|n| n.kind() == ":=") {
                        if let Some(left) = node.child_by_field_name("left") {
                            let right = node
                                .child_by_field_name("right")
                                .filter(|_| node.kind() == "short_var_declaration");
                            let mut c = left.walk();
                            let names: Vec<Node> = left.named_children(&mut c).collect();
                            out.bind_values(&names, right, src, after());
                        }
                    }
                }
                "import_spec" => {
                    let mut names = Vec::new();
                    imports::bindings(Language::Go, node, src, &mut names);
                    if let Some(path) = node_field(node, "path", src) {
                        let path = path.trim_matches(|c| c == '"' || c == '`');
                        out.imports.extend(names.into_iter().map(|n| (n, path)));
                    }
                }
                "qualified_type" if node_field(node, "name", src) == Some(name) => {
                    out.types.extend(node_field(node, "package", src));
                }
                _ => {}
            }
        });
        out
    }

    /// Bind the names of a parameter or a `var`, `const` or `type` spec.
    fn bind_names(&mut self, node: Node, src: &'a str, range: Range<usize>) {
        // `xs ...pkg.T` is a slice.
        let ty = node
            .child_by_field_name("type")
            .filter(|_| matches!(node.kind(), "parameter_declaration" | "var_spec"));
        let mut c = node.walk();
        let names: Vec<Node> = node.children_by_field_name("name", &mut c).collect();
        if ty.is_none() && node.kind() == "var_spec" {
            let values = node.child_by_field_name("value");
            return self.bind_values(&names, values, src, range);
        }
        let of = ty.map_or(GoOwner::Unknown, |t| go_type_owner(t, src));
        for name in names {
            self.bind(name, src, range.clone(), of);
        }
    }

    /// Bind each of `names` to the type its value in the list `values` shows.
    fn bind_values(
        &mut self,
        names: &[Node],
        values: Option<Node>,
        src: &'a str,
        range: Range<usize>,
    ) {
        let mut types = Vec::new();
        if let Some(list) = values {
            let mut c = list.walk();
            types.extend(list.named_children(&mut c).map(|v| go_value_owner(v, src)));
        }
        // `a, b := f()` has fewer values than names.
        if types.len() != names.len() {
            types = vec![GoOwner::Unknown; names.len()];
        }
        for (name, of) in names.iter().zip(types) {
            self.bind(*name, src, range.clone(), of);
        }
    }

    /// Bind each name of an expression list, of unknown type.
    fn bind_list(&mut self, list: Node, src: &'a str, range: Range<usize>) {
        let mut c = list.walk();
        for name in list.named_children(&mut c) {
            self.bind(name, src, range.clone(), GoOwner::Unknown);
        }
    }

    fn bind(&mut self, name: Node, src: &'a str, range: Range<usize>, of: GoOwner<'a>) {
        if let Some(text) = src.get(name.byte_range()) {
            let all = self.bindings.entry(text).or_default();
            all.push(GoBinding { range, of });
        }
    }
}

/// The owner of the members of the types `T`, `*T` and `T[..]`, where `T` may
/// be `pkg.T`; unknown for any other.
fn go_type_owner<'a>(ty: Node, src: &'a str) -> GoOwner<'a> {
    let Some(ty) = go_plain_type(ty) else {
        return GoOwner::Unknown;
    };
    let owner = match ty.kind() {
        "type_identifier" => src.get(ty.byte_range()).map(GoOwner::Type),
        "qualified_type" => node_field(ty, "package", src)
            .zip(node_field(ty, "name", src))
            .map(|(package, name)| GoOwner::Package(package, name)),
        _ => None,
    };
    owner.unwrap_or(GoOwner::Unknown)
}

/// The owner of the members of the values `T{..}`, `&T{..}` and `new(T)`;
/// unknown for any other.
fn go_value_owner<'a>(value: Node, src: &'a str) -> GoOwner<'a> {
    let ty = match value.kind() {
        "composite_literal" => value.child_by_field_name("type"),
        "unary_expression" if node_field(value, "operator", src) == Some("&") => value
            .child_by_field_name("operand")
            .filter(|o| o.kind() == "composite_literal")
            .and_then(|o| o.child_by_field_name("type")),
        "call_expression" if node_field(value, "function", src) == Some("new") => value
            .child_by_field_name("arguments")
            .and_then(|a| a.named_child(0)),
        _ => None,
    };
    ty.map_or(GoOwner::Unknown, |t| go_type_owner(t, src))
}

/// How many uses of `name` in a TypeScript or JavaScript file are bare ones
/// of a variable the file binds: no bare name reads a member, except in the
/// body of an enum. 0 if nothing in the file binds the name (`imported`: an
/// import does).
fn ecma_other_uses(tree: &Tree, src: &str, name: &str, imported: bool) -> usize {
    let mut bound = imported;
    let mut uses = 0;
    let mut enum_end = 0;
    walk(tree, |node| {
        let binds = |field: &str| {
            node.child_by_field_name(field)
                .is_some_and(|p| pattern_binds(p, src, name))
        };
        match node.kind() {
            "identifier" | "shorthand_property_identifier" => {
                let bare = node.start_byte() >= enum_end;
                uses += usize::from(bare && src.get(node.byte_range()) == Some(name));
            }
            "enum_body" => enum_end = enum_end.max(node.end_byte()),
            _ if bound => {}
            "variable_declarator" => bound = binds("name"),
            "arrow_function" | "catch_clause" => bound = binds("parameter"),
            // Without `const`, `let` or `var` the loop assigns to an outer name.
            "for_in_statement" => {
                bound = node.child_by_field_name("kind").is_some() && binds("left");
            }
            "formal_parameters" => {
                let mut c = node.walk();
                bound = node
                    .named_children(&mut c)
                    .any(|p| pattern_binds(p, src, name));
            }
            "function_declaration"
            | "generator_function_declaration"
            | "function_expression"
            | "generator_function"
            | "class_declaration"
            | "class" => bound = node_field(node, "name", src) == Some(name),
            _ => {}
        }
    });
    if bound {
        uses
    } else {
        0
    }
}

/// Whether the TypeScript or JavaScript binding pattern or parameter
/// `pattern` binds `name`. Default values and keys bind nothing.
fn pattern_binds(pattern: Node, src: &str, name: &str) -> bool {
    let mut stack = vec![pattern];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "identifier" | "shorthand_property_identifier_pattern" => {
                if src.get(node.byte_range()) == Some(name) {
                    return true;
                }
            }
            "required_parameter" | "optional_parameter" => {
                stack.extend(node.child_by_field_name("pattern"));
            }
            "assignment_pattern" | "object_assignment_pattern" => {
                stack.extend(node.child_by_field_name("left"));
            }
            "pair_pattern" => stack.extend(node.child_by_field_name("value")),
            "array_pattern" | "object_pattern" | "rest_pattern" => {
                let mut c = node.walk();
                stack.extend(node.named_children(&mut c));
            }
            _ => {}
        }
    }
    false
}

/// The enums one version of a TypeScript file declares, at any depth: plain,
/// `const`, `declare` and exported ones.
#[derive(Default)]
struct TsEnums<'a> {
    names: HashSet<&'a str>,
    /// (enum, member) pairs; a string-named member without its quotes.
    members: HashSet<(&'a str, &'a str)>,
}

/// The enums version `v` of `f` declares; none for another language. `None`
/// if they are unknown: no tree, or an enum with a syntax error.
fn file_enums<'a>(f: &FileAnalysis<'a>, v: usize) -> Option<TsEnums<'a>> {
    let src = f.src[v];
    if !matches!(f.lang, Language::TypeScript | Language::Tsx) || !src.contains("enum") {
        return Some(TsEnums::default());
    }
    ts_enums(&*f.tree(v)?, src)
}

fn ts_enums<'a>(tree: &Tree, src: &'a str) -> Option<TsEnums<'a>> {
    let mut out = TsEnums::default();
    let mut broken = false;
    walk(tree, |node| {
        if node.kind() != "enum_declaration" {
            return;
        }
        broken |= node.has_error();
        let (Some(name), Some(body)) = (
            node_field(node, "name", src),
            node.child_by_field_name("body"),
        ) else {
            return;
        };
        out.names.insert(name);
        let mut c = body.walk();
        for child in body.named_children(&mut c) {
            let key = match child.kind() {
                "enum_assignment" => child.child_by_field_name("name"),
                _ => Some(child),
            };
            if let Some(member) = key.and_then(|k| enum_member_name(k, src)) {
                out.members.insert((name, member));
            }
        }
    });
    (!broken).then_some(out)
}

fn node_field<'a>(node: Node, field: &str, src: &'a str) -> Option<&'a str> {
    src.get(node.child_by_field_name(field)?.byte_range())
}

/// The name an enum member's name node gives it: `B`, `'B'` or `['B']`.
fn enum_member_name<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    match node.kind() {
        "property_identifier" => src.get(node.byte_range()),
        "string" => plain_string(node, src),
        "computed_property_name" => node.named_child(0).and_then(|n| plain_string(n, src)),
        _ => None,
    }
}

/// The value of a non-empty string literal without escapes.
fn plain_string<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    if node.kind() != "string" {
        return None;
    }
    let text = src.get(node.byte_range())?;
    let inner = text.get(1..text.len().checked_sub(1)?)?;
    (!inner.is_empty() && !inner.contains('\\')).then_some(inner)
}

/// Whether every base definition of `name` is a member of a TypeScript enum
/// (`enums`: each file's base enums). The parser makes members entities only
/// in some enums, so the name-only rule can't judge them.
fn only_enum_members(files: &[FileAnalysis], enums: &[Option<TsEnums>], name: &str) -> bool {
    files.iter().zip(enums).all(|(f, enums)| {
        if !f.simple[BASE].contains(name) {
            return true;
        }
        let Some(enums) = enums else {
            return false;
        };
        f.entities[BASE]
            .iter()
            .filter(|e| is_definition(e))
            .map(|e| strip_dup_suffix(&e.name))
            .filter(|n| simple_name(n) == Some(name))
            .all(|n| {
                n.rsplit_once('.').is_some_and(|(container, member)| {
                    let owner = container.rsplit(['.', '/']).next().unwrap_or(container);
                    enums.members.contains(&(strip_dup_suffix(owner), member))
                })
            })
    })
}

/// Whether `lang` can use a TypeScript enum.
fn uses_ts(lang: Language) -> bool {
    matches!(
        lang,
        Language::TypeScript | Language::Tsx | Language::JavaScript
    )
}

/// The language whose definitions code in `lang` can refer to: its own, with
/// TypeScript, TSX and JavaScript, which import each other, as one.
fn family(lang: Language) -> Language {
    if uses_ts(lang) {
        Language::TypeScript
    } else {
        lang
    }
}

/// `node` without the parentheses and `!` around it: `(E)`, `E!` -> `E`.
fn unwrapped(mut node: Node) -> Node {
    while matches!(
        node.kind(),
        "parenthesized_expression" | "non_null_expression"
    ) {
        let Some(inner) = node.named_child(0) else {
            break;
        };
        node = inner;
    }
    node
}

/// Whether `value` is an object literal with a key `member`, also as
/// `{..} as const`, `{..} satisfies T` or `Object.freeze({..})`.
fn object_has_key(value: Node, src: &str, member: &str) -> bool {
    let mut node = value;
    loop {
        node = unwrapped(node);
        let inner = match node.kind() {
            "as_expression" | "satisfies_expression" => node.named_child(0),
            "call_expression" if node_field(node, "function", src) == Some("Object.freeze") => node
                .child_by_field_name("arguments")
                .and_then(|a| a.named_child(0)),
            _ => break,
        };
        let Some(inner) = inner else {
            return false;
        };
        node = inner;
    }
    if node.kind() != "object" {
        return false;
    }
    let mut c = node.walk();
    let found = node.named_children(&mut c).any(|entry| {
        let key = match entry.kind() {
            "pair" => entry.child_by_field_name("key"),
            "method_definition" => entry.child_by_field_name("name"),
            "shorthand_property_identifier" => {
                return src.get(entry.byte_range()) == Some(member);
            }
            _ => None,
        };
        key.and_then(|k| enum_member_name(k, src)) == Some(member)
    });
    found
}

/// Whether `tree` declares a variable `name` that is an object literal with
/// a key `member`: what an enum of that name may have become.
fn object_declared(tree: &Tree, src: &str, name: &str, member: &str) -> bool {
    let mut found = false;
    walk(tree, |node| {
        found = found
            || (node.kind() == "variable_declarator"
                && node_field(node, "name", src) == Some(name)
                && node
                    .child_by_field_name("value")
                    .is_some_and(|v| object_has_key(v, src, member)));
    });
    found
}

/// A name only TypeScript enum members had in base, which one side removed.
/// [`broken_references`] counts its uses with this: every `X.B` where `X` is
/// not known to be something else. `X` may be the enum under a name nothing
/// here can resolve (`require`, a default import, a barrel file's alias), so
/// an unresolved one counts.
struct LostMember<'a> {
    member: &'a str,
    /// The enums that had the member and no longer offer it.
    enums: HashSet<&'a str>,
    /// Enums and objects of the merge that do offer a member of that name.
    offering: HashSet<&'a str>,
}

impl<'a> LostMember<'a> {
    /// `None` if some file's enums are unknown.
    fn new(
        files: &[FileAnalysis],
        base: &[Option<TsEnums<'a>>],
        merged: &[Option<TsEnums<'a>>],
        member: &'a str,
    ) -> Option<Self> {
        let mut offering = HashSet::new();
        for enums in merged {
            let having = enums.as_ref()?.members.iter();
            offering.extend(having.filter(|(_, m)| *m == member).map(|(e, _)| *e));
        }
        let mut lost = HashSet::new();
        for (f, enums) in files.iter().zip(base) {
            for &(name, m) in &enums.as_ref()?.members {
                if m != member || offering.contains(name) {
                    continue;
                }
                let tree = &*f.tree(MERGED)?;
                let src = f.src[MERGED];
                if object_declared(tree, src, name, member)
                    || namespace_mentions(tree, src, name, member)
                {
                    offering.insert(name);
                } else {
                    lost.insert(name);
                }
            }
        }
        offering.retain(|name| !lost.contains(name));
        Some(Self {
            member,
            enums: lost,
            offering,
        })
    }

    /// How often version `v` of `f` may use the member: `X.B` (also in a
    /// type) and `const { B } = ..`, but no bare `B` (one in the enum's own
    /// body is [`broken_enum_members`]' to report) and no key `{ B: 1 }`.
    /// `None` without a tree.
    fn possible_uses(&self, f: &FileAnalysis, v: usize) -> Option<usize> {
        if !uses_ts(f.lang) || !f.src[v].contains(self.member) {
            return Some(0);
        }
        let (tree, src) = (&*f.tree(v)?, f.src[v]);
        let names = LocalNames::new(tree, src, self.member);
        let unrelated = |object: Option<Node>| {
            object.map(unwrapped).is_some_and(|o| match o.kind() {
                "identifier" => src.get(o.byte_range()).is_some_and(|name| {
                    names.is_other_value(name, o.start_byte())
                        || (!names.unknown.contains(name)
                            && self
                                .offering
                                .contains(names.imports.get(name).unwrap_or(&name)))
                }),
                "member_expression" | "nested_identifier" => {
                    node_field(o, "property", src).is_some_and(|p| self.offering.contains(p))
                }
                _ => false,
            })
        };
        let mut uses = 0;
        walk(tree, |node| {
            let (key, object) = match node.kind() {
                "member_expression" | "nested_identifier" => ("property", "object"),
                "nested_type_identifier" => ("name", "module"),
                "pair_pattern" => {
                    uses += usize::from(node_field(node, "key", src) == Some(self.member));
                    return;
                }
                "shorthand_property_identifier_pattern" => {
                    uses += usize::from(src.get(node.byte_range()) == Some(self.member));
                    return;
                }
                _ => return,
            };
            if node_field(node, key, src) == Some(self.member)
                && !unrelated(node.child_by_field_name(object))
            {
                uses += 1;
            }
        });
        Some(uses)
    }
}

/// What the names one file binds are, as far as [`LostMember`] needs it.
struct LocalNames<'a> {
    /// Imported names by the local name they get: `{ F as G }` is `G` -> `F`.
    imports: HashMap<&'a str, &'a str>,
    /// Variables that are an object literal with the member as a key.
    objects: HashSet<&'a str>,
    /// Parameters with a type that is no enum object (`any`, `string`,
    /// `{ .. }`), each with the function it belongs to.
    params: HashMap<&'a str, Vec<Range<usize>>>,
    /// Names something else binds, which could be the enum: `const X = E`,
    /// `const { E } = require(..)`, a parameter of unknown type.
    unknown: HashSet<&'a str>,
}

impl<'a> LocalNames<'a> {
    fn new(tree: &Tree, src: &'a str, member: &str) -> Self {
        let mut out = Self {
            imports: HashMap::new(),
            objects: HashSet::new(),
            params: HashMap::new(),
            unknown: HashSet::new(),
        };
        let ident = |n: Node| {
            (n.kind() == "identifier")
                .then(|| src.get(n.byte_range()))
                .flatten()
        };
        walk(tree, |node| {
            match node.kind() {
                "import_specifier" => {
                    if let (Some(name), Some(alias)) = (
                        node_field(node, "name", src),
                        node_field(node, "alias", src),
                    ) {
                        out.imports.insert(alias, name);
                    }
                }
                "variable_declarator" => {
                    let object = node
                        .child_by_field_name("value")
                        .is_some_and(|v| object_has_key(v, src, member));
                    if let Some(name) = node.child_by_field_name("name").and_then(ident) {
                        if object {
                            out.objects.insert(name);
                        } else {
                            out.unknown.insert(name);
                        }
                    }
                }
                "shorthand_property_identifier_pattern" => {
                    out.unknown.extend(src.get(node.byte_range()));
                }
                "pair_pattern"
                | "array_pattern"
                | "rest_pattern"
                | "assignment_pattern"
                | "object_assignment_pattern" => {
                    let mut c = node.walk();
                    out.unknown
                        .extend(node.named_children(&mut c).filter_map(ident));
                }
                "for_in_statement" => {
                    let left = node.child_by_field_name("left");
                    out.unknown.extend(left.and_then(ident));
                }
                "function_declaration"
                | "generator_function_declaration"
                | "class_declaration"
                | "abstract_class_declaration" => {
                    out.unknown.extend(node_field(node, "name", src));
                }
                _ => {}
            }
            // `o => ..`, then every form with a parameter list.
            if node.kind() == "arrow_function" {
                let only = node.child_by_field_name("parameter");
                out.unknown.extend(only.and_then(ident));
            }
            let Some(list) = node.child_by_field_name("parameters") else {
                return;
            };
            let mut c = list.walk();
            for p in list.named_children(&mut c) {
                let Some(name) = p.child_by_field_name("pattern").or(Some(p)).and_then(ident)
                else {
                    continue;
                };
                let plain = p
                    .child_by_field_name("type")
                    .and_then(|t| t.named_child(0))
                    .is_some_and(|t| matches!(t.kind(), "predefined_type" | "object_type"));
                if plain {
                    out.params.entry(name).or_default().push(node.byte_range());
                } else {
                    out.unknown.insert(name);
                }
            }
        });
        out
    }

    /// Whether `name`, used at byte `at`, is known to be a value that is not
    /// an enum.
    fn is_other_value(&self, name: &str, at: usize) -> bool {
        !self.unknown.contains(name)
            && (self.objects.contains(name)
                || self
                    .params
                    .get(name)
                    .is_some_and(|fns| fns.iter().any(|f| f.contains(&at))))
    }
}

/// How often `tree` uses member `B` of enum `E` (`key`): `E.B` and `E['B']`,
/// also in a type, where `E` is the enum the file declares or imports, under
/// its local name, or `ns.E` for a namespace the file imports or declares.
/// With `bare`, also a plain `B` inside the body of `E` itself (`C = B | 4`).
fn ts_enum_uses(tree: &Tree, src: &str, key: (&str, &str), bare: bool) -> usize {
    let (name, member) = key;
    if !src.contains(member) {
        return 0;
    }
    let text = |n: Node| src.get(n.byte_range());
    let mut locals: HashSet<&str> = HashSet::new();
    let mut spaces: HashSet<&str> = HashSet::new();
    walk(tree, |node| match node.kind() {
        "enum_declaration" if node_field(node, "name", src) == Some(name) => {
            locals.insert(name);
        }
        "import_clause" => {
            let mut c = node.walk();
            let default = node
                .named_children(&mut c)
                .find(|n| n.kind() == "identifier");
            if default.and_then(text) == Some(name) {
                locals.insert(name);
            }
        }
        "import_specifier" if node_field(node, "name", src) == Some(name) => {
            locals.extend(node_field(node, "alias", src).or(Some(name)));
        }
        "namespace_import" => {
            let mut c = node.walk();
            let id = node
                .named_children(&mut c)
                .find(|n| n.kind() == "identifier");
            spaces.extend(id.and_then(text));
        }
        "internal_module" => spaces.extend(node_field(node, "name", src)),
        _ => {}
    });
    if locals.is_empty() && spaces.is_empty() {
        return 0;
    }
    let is_enum = |node: Option<Node>| {
        node.map(unwrapped).is_some_and(|n| match n.kind() {
            "identifier" => text(n).is_some_and(|t| locals.contains(t)),
            "member_expression" | "nested_identifier" => {
                node_field(n, "property", src) == Some(name)
                    && node_field(n, "object", src).is_some_and(|o| spaces.contains(o))
            }
            _ => false,
        })
    };
    let mut uses = 0;
    let mut own_body = 0..0;
    walk(tree, |node| {
        let used = match node.kind() {
            "member_expression" => {
                node_field(node, "property", src) == Some(member)
                    && is_enum(node.child_by_field_name("object"))
            }
            "subscript_expression" => {
                node.child_by_field_name("index")
                    .and_then(|i| plain_string(i, src))
                    == Some(member)
                    && is_enum(node.child_by_field_name("object"))
            }
            "nested_type_identifier" => {
                node_field(node, "name", src) == Some(member)
                    && is_enum(node.child_by_field_name("module"))
            }
            "enum_declaration" => {
                if node_field(node, "name", src) == Some(name) {
                    own_body = node
                        .child_by_field_name("body")
                        .map_or(0..0, |b| b.byte_range());
                }
                false
            }
            // Member names are property identifiers: this is in a value.
            "identifier" => {
                bare && own_body.contains(&node.start_byte()) && text(node) == Some(member)
            }
            _ => false,
        };
        uses += usize::from(used);
    });
    uses
}

/// Whether a namespace called `name` (which TypeScript merges with an enum of
/// that name) mentions `member`, and so may export it.
fn namespace_mentions(tree: &Tree, src: &str, name: &str, member: &str) -> bool {
    let mut found = false;
    walk(tree, |node| {
        found = found
            || (matches!(node.kind(), "internal_module" | "module")
                && node_field(node, "name", src).and_then(|n| n.rsplit('.').next()) == Some(name)
                && node_field(node, "body", src).is_some_and(|b| mentions(b, member)));
    });
    found
}

/// Check 1, for TypeScript enum members: one side removed `B` from enum `E`,
/// which stays, and the other side added a use of it ([`ts_enum_uses`]).
/// The parser keeps an enum with implicit values whole, so
/// [`broken_references`] sees no `B` there, and it could not tell `E.B` from
/// another `B` anyway (bead yonk-zdx9t).
///
/// Uses it can't tie to `E` are that rule's to report, where the parser did
/// make `B` an entity, and so is a removed enum. An imported `E` is matched by
/// name, not by the module it comes from: two enums of one name count as one.
fn broken_enum_members(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let may_lose = |f: &FileAnalysis| {
        matches!(f.lang, Language::TypeScript | Language::Tsx)
            && f.src[BASE] != f.src[MERGED]
            && f.src[BASE].contains("enum")
    };
    if !files.iter().any(may_lose) {
        return;
    }
    let mut enums: [TsEnums; 4] = Default::default();
    for f in files {
        for (v, all) in enums.iter_mut().enumerate() {
            let Some(e) = file_enums(f, v) else {
                return; // Unknown members: report nothing.
            };
            all.names.extend(e.names);
            all.members.extend(e.members);
        }
    }
    let has = |v: usize, key: &(&str, &str)| enums[v].members.contains(key);
    let base: BTreeSet<(&str, &str)> = enums[BASE]
        .members
        .iter()
        .filter(|key| !has(MERGED, key) && enums[MERGED].names.contains(key.0))
        .copied()
        .collect();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (x, y) = (side.version(), side.other().version());
        for &key in &base {
            let (name, member) = key;
            if has(x, &key) || !has(y, &key) || !enums[x].names.contains(name) {
                continue;
            }
            let elsewhere = opaque
                .iter()
                .any(|text| mentions(text, name) && mentions(text, member))
                || files.iter().any(|f| {
                    let src = f.src[MERGED];
                    // Without a tree, a text with both names may hold one.
                    src.contains(name)
                        && src.contains(member)
                        && f.tree(MERGED)
                            .map_or(true, |t| namespace_mentions(&t, src, name, member))
                });
            if elsewhere {
                continue;
            }
            // Only a file that names the member can use it.
            let may_use = |f: &&FileAnalysis| uses_ts(f.lang) && f.src[MERGED].contains(member);
            for f in files.iter().filter(may_use) {
                let (Some(merged), Some(removing)) = (f.tree(MERGED), f.tree(x)) else {
                    continue;
                };
                // A `B` the file binds itself is what a bare `B` means.
                let bare = !f.simple[MERGED].contains(member)
                    && f.imported(MERGED).is_some_and(|i| !i.contains(member));
                let extra = ts_enum_uses(&merged, f.src[MERGED], key, bare)
                    .saturating_sub(ts_enum_uses(&removing, f.src[x], key, bare));
                if extra > 0 {
                    out.push(Finding {
                        path: f.path.map(str::to_string),
                        kind: FindingKind::BrokenReference,
                        symbol: member.to_string(),
                        side: Some(side),
                        message: format!(
                            "`{name}.{member}` was renamed or deleted by {}, but {} added \
                             {extra} use{} of it that the merge kept",
                            side.name(),
                            side.other().name(),
                            if extra == 1 { "" } else { "s" },
                        ),
                    });
                }
            }
        }
    }
}

/// Check 1, for definitions [`broken_references`] does not cover: a name that
/// some input version defines and no merged file does, where the name is
/// either a definition a side added (not in base), or a Go struct field or
/// interface method (members are not entities). A file whose merged text uses
/// the name more often than every version that lacks the definition is
/// reported. This catches a use kept from one side whose definition the other
/// side deleted from a struct in another file, and a use kept from one side
/// whose definition a conflict resolution dropped in another file (the merge
/// of each file was clean, the combined result does not compile).
///
/// Go members are only scanned when some Go type declaration changed between
/// versions; otherwise no field can have gone missing. Any failed scan makes
/// the name unknown, and it is not reported.
///
/// As in [`broken_references`], only files of a language [`family`] that
/// defined the name (Go, for a field or interface method) are searched for
/// uses, and a [`MemberFilter`] drops the uses proven to be of something else.
fn dropped_definitions(
    files: &[FileAnalysis],
    opaque: &[&str],
    go_modules: &arity::GoModules,
    out: &mut Vec<Finding>,
) {
    let entity_in = |v: usize, name: &str| files.iter().any(|f| f.simple[v].contains(name));
    let scan_members = files.iter().any(FileAnalysis::types_changed);
    // Members per file and version; a file whose types never changed has the
    // same members in every version, so its merged scan stands in for all.
    let mut members: Vec<[Option<&HashSet<&str>>; 4]> = Vec::new();
    if scan_members {
        for f in files.iter().filter(|f| f.lang == Language::Go) {
            let changed = f.types_changed();
            let mut row = [None; 4];
            for (v, slot) in row.iter_mut().enumerate() {
                let Some(m) = f.members(if changed { v } else { MERGED }) else {
                    return; // A scan failed: members are unknown.
                };
                *slot = Some(m);
            }
            members.push(row);
        }
    }
    let member_in = |v: usize, name: &str| {
        members
            .iter()
            .any(|row| row[v].is_some_and(|m| m.contains(name)))
    };
    let defined = |v: usize, name: &str| entity_in(v, name) || member_in(v, name);

    let mut candidates: BTreeSet<&str> = BTreeSet::new();
    for f in files {
        for v in [OURS, THEIRS] {
            candidates.extend(
                f.simple[v]
                    .iter()
                    .map(String::as_str)
                    // Private names are `privates_ecma`'s.
                    .filter(|n| !n.starts_with('#') && !entity_in(BASE, n)),
            );
        }
    }
    for row in &members {
        for m in row[..MERGED].iter().flatten() {
            candidates.extend(m.iter().copied());
        }
    }

    for name in candidates {
        if defined(MERGED, name) || opaque.iter().any(|text| mentions(text, name)) {
            continue;
        }
        let lacking: Vec<usize> = [BASE, OURS, THEIRS]
            .into_iter()
            .filter(|&v| !defined(v, name))
            .collect();
        if lacking.is_empty() {
            continue; // Every input defined it: no version to compare uses with.
        }
        // The existing rule already reports a base entity one side removed.
        let removed_by = match lacking[..] {
            [v] if v != BASE => Some(if v == OURS {
                MergeSide::Ours
            } else {
                MergeSide::Theirs
            }),
            _ => None,
        };
        let inputs = [BASE, OURS, THEIRS];
        let mut families: HashSet<Language> = files
            .iter()
            .filter(|f| inputs.iter().any(|&v| f.simple[v].contains(name)))
            .map(|f| family(f.lang))
            .collect();
        if inputs.iter().any(|&v| member_in(v, name)) {
            families.insert(Language::Go);
        }
        let mut found = Vec::new();
        for f in files {
            if !families.contains(&family(f.lang)) {
                continue;
            }
            let Some(merged) = f.refs(MERGED, name) else {
                found.clear();
                break;
            };
            let mut baseline = Some(0);
            for &v in &lacking {
                baseline = baseline.zip(f.refs(v, name)).map(|(a, b)| a.max(b));
            }
            let Some(baseline) = baseline else {
                found.clear();
                break;
            };
            if merged > baseline {
                found.push((f, merged - baseline));
            }
        }
        let filter = MemberFilter::new(files, go_modules, name, &lacking);
        for (f, raw) in found {
            let extra = filter.member_extra(f, raw);
            if extra == 0 {
                continue;
            }
            let uses = if extra == 1 { "use" } else { "uses" };
            let message = match removed_by {
                Some(side) => format!(
                    "`{name}` was renamed or deleted by {}, but {} added {extra} {uses} of it \
                     that the merge kept",
                    side.name(),
                    side.other().name(),
                ),
                None => {
                    let by = match (defined(OURS, name), defined(THEIRS, name)) {
                        (true, true) => "both sides",
                        (true, false) => "ours",
                        (false, true) => "theirs",
                        (false, false) => "base",
                    };
                    format!(
                        "`{name}` is defined by {by} but by no file of the merged result, \
                         which still has {extra} more {uses} of it; the resolution dropped \
                         its definition"
                    )
                }
            };
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::BrokenReference,
                symbol: name.to_string(),
                side: removed_by,
                message,
            });
        }
    }
}

/// Check 1, for imports: uses of a name whose import one side removed.
/// Imports bind names per file, so this looks at one file at a time: the
/// name was imported in base and by the other side, the merged file neither
/// imports nor defines it, and it uses it more often than the removing side.
/// A name the removing side still uses unbound (a test runner global) is
/// ambient there, not lost, and is not reported. Only a side whose import
/// statements differ from base's is scanned.
///
/// In Rust, the merged file must use it where no local, generic, item or glob
/// import binds it ([`imports::used_free`]), and the removing side's uses count
/// as ambient only under the same rule ([`lost_uses`]).
///
/// In Go, the package of a qualified type (`var x codec.T`) is a use too,
/// counted apart from the other identifiers (see [`Scan`]).
///
/// With `rebound` (bead yonk-js91, nest 5d1b19b sse-stream.spec.ts), it is
/// reported when the other side added bare uses of the name: those were
/// written against the import (chai's `expect(x).to.equal(y)`), and the
/// merge rebinds them to the global (vitest's `expect`, no `.to`).
fn broken_imports(f: &FileAnalysis, rebound: bool, out: &mut Vec<Finding>) {
    let base_imports = f.import_texts(BASE);
    if base_imports.is_empty() {
        return;
    }
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (x, y) = (side.version(), side.other().version());
        if f.import_texts(x) == base_imports {
            continue;
        }
        let (Some(base), Some(removing), Some(other), Some(merged)) = (
            f.imported(BASE),
            f.imported(x),
            f.imported(y),
            f.imported(MERGED),
        ) else {
            continue; // A scan failed: unknown, report nothing.
        };
        let mut names: Vec<&str> = base
            .iter()
            .copied()
            .filter(|n| {
                !removing.contains(n)
                    && other.contains(n)
                    && !merged.contains(n)
                    // `simple` also has methods, which bind no bare name;
                    // `used_free` knows which definitions do in Rust.
                    && (f.lang.name() == "rust"
                        || !f.simple[MERGED].contains(*n) && !f.simple[x].contains(*n))
            })
            .collect();
        if names.is_empty() {
            continue;
        }
        let (Some(used_tree), Some(own_tree)) = (f.tree(MERGED), f.tree(x)) else {
            continue; // Unknown, as above.
        };
        names.retain(|n| imports::used_free(f.lang, &used_tree, f.src[MERGED], n));
        names.sort_unstable();
        for name in names {
            let (Some(uses), Some(own), Some(own_bare), Some(pkg), Some(own_pkg)) = (
                f.refs(MERGED, name),
                f.refs(x, name),
                f.bare_refs(x, name),
                f.package_refs(MERGED, name),
                f.package_refs(x, name),
            ) else {
                continue;
            };
            // The removing side still uses the name without importing or
            // defining it: it gets the name some other way (a test runner
            // global like jest's `expect` after dropping chai's, an ambient
            // type), so the merged uses are not broken by the removal. This
            // matches the merge's own filter (`merge::unbound::lost`). Only
            // bare uses count (bead yonk-mvsb): a property `obj.expect` or a
            // key `expect: 1` doesn't use the name.
            let lost = lost_uses(
                f.lang,
                (&used_tree, f.src[MERGED]),
                (&own_tree, f.src[x]),
                name,
            )
            .filter(|n| *n > 0);
            if lost.is_none() && own_bare + own_pkg > 0 && !(rebound && added_bare(f, y, name)) {
                continue;
            }
            // Added package uses count even when the merge lost as many
            // unrelated ones (a field `j.codec` the other side dropped).
            let extra = lost.unwrap_or_else(|| {
                (uses + pkg)
                    .saturating_sub(own + own_pkg)
                    .max(pkg.saturating_sub(own_pkg))
            });
            if extra > 0 {
                out.push(Finding {
                    path: f.path.map(str::to_string),
                    kind: FindingKind::BrokenReference,
                    symbol: name.to_string(),
                    side: Some(side),
                    message: format!(
                        "{} removed the import of `{name}`, but {} added {extra} use{} of it \
                         that the merge kept",
                        side.name(),
                        side.other().name(),
                        if extra == 1 { "" } else { "s" },
                    ),
                });
            }
        }
    }
}

/// Whether version `v` uses `name` bare, or as the package of a Go type,
/// more often than base does. A failed scan counts as yes: unknown is never
/// trusted clean.
fn added_bare(f: &FileAnalysis, v: usize, name: &str) -> bool {
    let more = |base: Option<usize>, side: Option<usize>| match (base, side) {
        (Some(base), Some(side)) => side > base,
        _ => true,
    };
    more(f.bare_refs(BASE, name), f.bare_refs(v, name))
        || more(f.package_refs(BASE, name), f.package_refs(v, name))
}

/// Whether `c` is a character of an identifier: letter, digit, `_` or `$`.
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// Whether `text` contains `name` as a whole word (not inside a longer
/// identifier): no [word](is_word) character beside it.
fn mentions(text: &str, name: &str) -> bool {
    text.match_indices(name).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + name.len()..].chars().next();
        !before.is_some_and(is_word) && !after.is_some_and(is_word)
    })
}

/// Names a language lets a scope define more than once (its pack's
/// `may_repeat`): Go's `init` and the blank identifier `_`.
fn may_repeat(lang: Language, name: &str) -> bool {
    lang.may_repeat(name)
}

/// Whether `name` is the opening or closing line of a Go declaration group
/// (`var (`, `var )`), which the parser keeps as entities for the merge. They
/// declare nothing: only the names inside the group do ([`go_declared`]).
fn is_group_bracket(lang: Language, name: &str) -> bool {
    lang == Language::Go
        && matches!(
            name,
            "const (" | "const )" | "var (" | "var )" | "type (" | "type )"
        )
}

/// How often version `v` of a Go file declares each package-level name.
/// Unlike [`FileAnalysis::defs`] it has every name of a spec (`a, b = 1, 2`),
/// but no methods. `None` when the version has no syntax tree.
fn go_declared<'a>(f: &FileAnalysis<'a>, v: usize) -> Option<HashMap<&'a str, usize>> {
    let tree = f.tree(v)?;
    let src = f.src[v];
    let mut names: HashMap<&'a str, usize> = HashMap::new();
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        let mut c = node.walk();
        match node.kind() {
            "source_file" | "const_declaration" | "var_declaration" | "var_spec_list"
            | "type_declaration" => stack.extend(node.named_children(&mut c)),
            "function_declaration" | "const_spec" | "var_spec" | "type_spec" | "type_alias" => {
                // The commas between names have the field `name` too.
                let declared = node
                    .children_by_field_name("name", &mut c)
                    .filter(|n| matches!(n.kind(), "identifier" | "type_identifier"))
                    .filter_map(|n| src.get(n.byte_range()))
                    .filter(|name| !may_repeat(f.lang, name));
                for name in declared {
                    *names.entry(name).or_insert(0) += 1;
                }
            }
            _ => {}
        }
    }
    Some(names)
}

/// The texts of every definition named `name` in version `v`, sorted, with
/// trailing whitespace trimmed.
fn def_texts<'a>(f: &FileAnalysis<'a>, v: usize, name: &str) -> Vec<&'a str> {
    let src = f.src[v];
    let mut texts: Vec<&str> = f.entities[v]
        .iter()
        .filter(|e| is_definition(e) && strip_dup_suffix(&e.name) == name)
        .filter_map(|e| src.get(e.span.clone()))
        .map(str::trim_end)
        .collect();
    texts.sort_unstable();
    texts
}

fn count(map: &HashMap<String, usize>, name: &str) -> usize {
    map.get(name).copied().unwrap_or(0)
}

/// Check 2, within one file: a name both sides added, differently. Where both
/// sides added a Go declaration group, the names in the groups are compared,
/// never the groups' own lines.
/// C# has overloads and partial types: see the `csharp` module.
fn duplicate_definitions(f: &FileAnalysis, out: &mut Vec<Finding>) {
    if csharp::is_csharp(f.lang) {
        return csharp::added_twice(f, out);
    }
    let mut grouped = false;
    for (name, &merged) in &f.defs[MERGED] {
        let base = count(&f.defs[BASE], name);
        let ours = count(&f.defs[OURS], name);
        let theirs = count(&f.defs[THEIRS], name);
        if merged == 0 || ours <= base || theirs <= base || may_repeat(f.lang, name) {
            continue;
        }
        let duplicated = merged > ours.max(theirs);
        if is_group_bracket(f.lang, name) {
            grouped |= duplicated;
            continue;
        }
        if !duplicated && def_texts(f, OURS, name) == def_texts(f, THEIRS, name) {
            continue; // Both sides added the very same definition.
        }
        // Two different additions merged into no more definitions than one
        // side has: nothing is defined twice (a person, or the merge,
        // resolved it to one), so it is not a duplicate. The kept definition
        // was still never seen by both authors: report it like an edit by
        // both sides, a review warning that fails nothing unless asked.
        let (kind, message) = if duplicated {
            (
                FindingKind::DuplicateDefinition,
                duplicate_message(name, merged),
            )
        } else {
            (FindingKind::BothEdited, one_kept_message(name, merged))
        };
        out.push(Finding {
            path: f.path.map(str::to_string),
            kind,
            symbol: name.clone(),
            side: None,
            message,
        });
    }
    if grouped {
        duplicates_in_groups(f, out);
    }
}

fn duplicate_message(name: &str, merged: usize) -> String {
    format!("both sides added `{name}`; the merged file defines it {merged} times")
}

fn one_kept_message(name: &str, merged: usize) -> String {
    let kept = if merged == 1 { "one" } else { "them" };
    format!("both sides added a different `{name}`; the merge keeps {kept}, review it")
}

/// The duplicates [`duplicate_definitions`] can't see in a Go file where both
/// sides added a declaration group: a spec's entity has its first name only.
fn duplicates_in_groups(f: &FileAnalysis, out: &mut Vec<Finding>) {
    let (Some(base), Some(ours), Some(theirs), Some(merged)) = (
        go_declared(f, BASE),
        go_declared(f, OURS),
        go_declared(f, THEIRS),
        go_declared(f, MERGED),
    ) else {
        return;
    };
    let duplicated = |b: usize, o: usize, t: usize, m: usize| o > b && t > b && m > o.max(t);
    let of = |names: &HashMap<&str, usize>, name: &str| names.get(name).copied().unwrap_or(0);
    let mut found: Vec<(&str, usize)> = merged
        .iter()
        .map(|(&name, &m)| (name, m))
        .filter(|&(name, m)| duplicated(of(&base, name), of(&ours, name), of(&theirs, name), m))
        .filter(|&(name, _)| {
            let [b, o, t, m] = [BASE, OURS, THEIRS, MERGED].map(|v| count(&f.defs[v], name));
            !duplicated(b, o, t, m) // Else it is reported already.
        })
        .collect();
    found.sort_unstable();
    out.extend(found.into_iter().map(|(name, m)| Finding {
        path: f.path.map(str::to_string),
        kind: FindingKind::DuplicateDefinition,
        symbol: name.to_string(),
        side: None,
        message: duplicate_message(name, m),
    }));
}

/// Check 2, across files: in Go every file of a directory is one package, so
/// a name added by ours in one file and by theirs in another collides. Where
/// each side added a declaration group of one kind, every name the groups'
/// files add is compared, never the groups' own lines.
fn go_cross_file_duplicates(files: &[FileAnalysis], out: &mut Vec<Finding>) {
    // (directory, name) -> path of the file that added it, per side.
    let mut added: [BTreeMap<(&str, &str), &str>; 2] = Default::default();
    // (directory, group line) -> the files where that side added such a group.
    let mut opened: [BTreeMap<(&str, &str), Vec<&FileAnalysis>>; 2] = Default::default();
    for f in files.iter().filter(|f| f.lang == Language::Go) {
        let Some(path) = f.path else { continue };
        // External test packages (`package p_test`) share the directory but
        // not the namespace.
        if path.ends_with("_test.go") {
            continue;
        }
        let dir = path.rsplit_once('/').map_or("", |(d, _)| d);
        for (i, v) in [OURS, THEIRS].into_iter().enumerate() {
            for (name, &n) in &f.defs[v] {
                if n > count(&f.defs[BASE], name)
                    && count(&f.defs[MERGED], name) > 0
                    && !may_repeat(f.lang, name)
                {
                    if is_group_bracket(f.lang, name) {
                        opened[i].entry((dir, name)).or_default().push(f);
                    } else {
                        added[i].insert((dir, name.as_str()), path);
                    }
                }
            }
        }
    }
    // An entity has its spec's first name only, so read all names from the
    // trees, but only where both sides added a group.
    for (i, v) in [OURS, THEIRS].into_iter().enumerate() {
        // By path: a file is here once per group line, but is read once.
        let group_files: BTreeMap<&str, &FileAnalysis> = opened[i]
            .iter()
            .filter(|(key, _)| opened[1 - i].contains_key(*key))
            .flat_map(|(_, group_files)| group_files)
            .filter_map(|&f| Some((f.path?, f)))
            .collect();
        for (path, f) in group_files {
            let (Some(base), Some(side), Some(merged)) = (
                go_declared(f, BASE),
                go_declared(f, v),
                go_declared(f, MERGED),
            ) else {
                continue;
            };
            for (name, n) in side {
                if n > base.get(name).copied().unwrap_or(0) && merged.contains_key(name) {
                    added[i].entry((go_dir(path), name)).or_insert(path);
                }
            }
        }
    }
    for (&(dir, name), &ours_path) in &added[0] {
        let Some(&theirs_path) = added[1].get(&(dir, name)) else {
            continue;
        };
        if ours_path == theirs_path {
            continue; // Same file: `duplicate_definitions` covers it.
        }
        out.push(Finding {
            path: Some(theirs_path.to_string()),
            kind: FindingKind::DuplicateDefinition,
            symbol: name.to_string(),
            side: None,
            message: format!(
                "ours added `{name}` in {ours_path} and theirs added `{name}` in {theirs_path}; \
                 both are in the same Go package"
            ),
        });
    }
}

/// Check 3: both sides edited the same definition, differently.
fn both_edited(f: &FileAnalysis, out: &mut Vec<Finding>) {
    let [base, ours, theirs, _] = &f.entities;
    let src = Sources {
        base: f.src[BASE],
        ours: f.src[OURS],
        theirs: f.src[THEIRS],
    };
    let edited = |c: &Change| matches!(c, Change::Modified | Change::Renamed { .. });
    let opts = MatchOptions::for_language(f.lang);
    for m in match_entities_with(base, ours, theirs, src, &opts) {
        if matches!(m.kind, EntityKind::Interstitial | EntityKind::Import)
            || !edited(&m.ours.change)
            || !edited(&m.theirs.change)
        {
            continue;
        }
        let b = entity_text(base, src.base, m.base);
        let o = entity_text(ours, src.ours, m.ours.index);
        let t = entity_text(theirs, src.theirs, m.theirs.index);
        if b.is_none() || o == b || t == b || o == t {
            continue;
        }
        let entities = || {
            [
                m.base.and_then(|i| base.get(i)),
                m.ours.index.and_then(|i| ours.get(i)),
                m.theirs.index.and_then(|i| theirs.get(i)),
            ]
        };
        if csharp::is_csharp(f.lang) && !csharp::one_definition(f, entities()) {
            continue;
        }
        // The symbol stays the key, which ties the finding to its entity.
        let name = strip_dup_suffix(&m.name);
        let shown = crate::parse::shown_member(f.lang, name);
        let shown = shown.as_deref().unwrap_or(name);
        out.push(Finding {
            path: f.path.map(str::to_string),
            kind: FindingKind::BothEdited,
            symbol: name.to_string(),
            side: None,
            message: format!(
                "both sides edited `{shown}`; the combined change was never seen by either \
                 side, review it"
            ),
        });
    }
}

/// The text of entity `i`, trailing whitespace trimmed.
fn entity_text<'a>(ents: &[Entity], src: &'a str, i: Option<usize>) -> Option<&'a str> {
    let e = ents.get(i?)?;
    src.get(e.span.clone()).map(str::trim_end)
}

/// Serial against parallel analysis (bead yonk-slg.70).
#[cfg(test)]
mod parallel_tests {
    use super::*;
    use std::path::PathBuf;

    /// Whether this process runs with the parse wall-clock cap off
    /// (`YONK_PARSE_CLOCK=0`). With it on, an unoptimized parse on a loaded
    /// machine can hit its one-second cap in one run and not in another,
    /// leaving a file unanalyzed: a difference from the clock, not the
    /// threads. The cap is read once per process, so a test cannot turn it
    /// off for itself; [`clock_off_or_rerun`] reruns it in a child.
    fn clock_off() -> bool {
        std::env::var(crate::parse::PARSE_CLOCK_ENV)
            .is_ok_and(|v| v.trim() == "0" || v.trim().eq_ignore_ascii_case("off"))
    }

    /// `true` when the parse clock is off, so `test` may run here; else
    /// runs `test` (its path in this binary) in a child process of this
    /// test binary with the clock off, asserts that it passed, and returns
    /// `false`.
    fn clock_off_or_rerun(test: &str) -> bool {
        if clock_off() {
            return true;
        }
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test, "--test-threads=1", "--nocapture"])
            .env(crate::parse::PARSE_CLOCK_ENV, "0")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success(),
            "{test} with the parse clock off failed:\n{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(stdout.contains("1 passed"), "{test} did not run:\n{stdout}");
        false
    }

    /// A file of a fixture merge: its path and base, ours, theirs, merged.
    type Fixture = (String, [String; 4]);

    /// One merge per fixture directory of `tests/fixtures`: each
    /// `base.<ext>`, `ours.<ext>`, `theirs.<ext>` and `expected.<ext>`
    /// (or `merged.<ext>`) as `<dir>/file.<ext>`, plus every file of a
    /// `crossfile/{base,ours,theirs,merged}` tree (a missing version is
    /// empty). Sorted by directory name.
    fn fixture_merges() -> Vec<(String, Vec<Fixture>)> {
        let root = crate::test_support::manifest_dir().join("../../tests/fixtures");
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(&root)
            .expect("tests/fixtures")
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        let read = |p: &Path| std::fs::read_to_string(p).unwrap_or_default();
        let mut merges = Vec::new();
        for dir in dirs {
            let name = dir.file_name().unwrap().to_string_lossy().into_owned();
            let mut files = Vec::new();
            let mut exts: Vec<String> = std::fs::read_dir(&dir)
                .into_iter()
                .flatten()
                .filter_map(|e| e.ok())
                .filter_map(|e| {
                    let file = e.file_name().to_string_lossy().into_owned();
                    file.strip_prefix("base.").map(str::to_string)
                })
                .collect();
            exts.sort();
            for ext in exts {
                let merged = ["expected", "merged"]
                    .iter()
                    .map(|m| dir.join(format!("{m}.{ext}")))
                    .find(|p| p.is_file());
                let Some(merged) = merged else { continue };
                files.push((
                    format!("{name}/file.{ext}"),
                    [
                        read(&dir.join(format!("base.{ext}"))),
                        read(&dir.join(format!("ours.{ext}"))),
                        read(&dir.join(format!("theirs.{ext}"))),
                        read(&merged),
                    ],
                ));
            }
            let cross = dir.join("crossfile");
            let mut rel = Vec::new();
            walk_files(&cross.join("merged"), "", &mut rel);
            rel.sort();
            for r in rel {
                files.push((
                    format!("{name}/{r}"),
                    ["base", "ours", "theirs", "merged"].map(|v| read(&cross.join(v).join(&r))),
                ));
            }
            if !files.is_empty() {
                merges.push((name, files));
            }
        }
        merges
    }

    fn walk_files(dir: &Path, prefix: &str, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let file = e.file_name().to_string_lossy().into_owned();
            let rel = if prefix.is_empty() {
                file
            } else {
                format!("{prefix}/{file}")
            };
            if e.path().is_dir() {
                walk_files(&e.path(), &rel, out);
            } else {
                out.push(rel);
            }
        }
    }

    fn versions(files: &[(String, [String; 4])]) -> Vec<FileVersions<'_>> {
        files
            .iter()
            .map(|(path, [base, ours, theirs, merged])| FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            })
            .collect()
    }

    /// A repository with no other files: every read is `None`.
    struct Empty;
    impl RepoFiles for Empty {
        fn read(&self, paths: &[String]) -> Vec<Option<String>> {
            vec![None; paths.len()]
        }
    }

    #[test]
    fn each_fixture_gets_the_same_findings_serial_and_parallel() {
        if !clock_off_or_rerun(
            "checks::parallel_tests::each_fixture_gets_the_same_findings_serial_and_parallel",
        ) {
            return;
        }
        let merges = fixture_merges();
        assert!(merges.len() > 100, "only {} fixtures found", merges.len());
        for (name, files) in &merges {
            let v = versions(files);
            let serial = check_merge_threads(&v, None, 1);
            assert_eq!(check_merge_threads(&v, None, 4), serial, "{name}");
        }
    }

    #[test]
    fn all_fixtures_as_one_merge_get_the_same_findings_serial_and_parallel() {
        if !clock_off_or_rerun(
            "checks::parallel_tests::all_fixtures_as_one_merge_get_the_same_findings_serial_and_parallel",
        ) {
            return;
        }
        let merges = fixture_merges();
        let files: Vec<(String, [String; 4])> =
            merges.into_iter().flat_map(|(_, files)| files).collect();
        let v = versions(&files);
        assert!(analysis_threads(&v) >= 1);
        let serial = check_merge_threads(&v, None, 1);
        assert!(
            serial.len() > 10,
            "the fixtures should hold findings: {serial:#?}"
        );
        for threads in [3, 16] {
            assert_eq!(
                check_merge_threads(&v, None, threads),
                serial,
                "{threads} threads"
            );
        }
        let repo = Empty;
        let serial_in = check_merge_threads(&v, Some(&repo), 1);
        assert_eq!(check_merge_in(&v, &repo), serial_in);
    }

    /// The source bytes of all four versions of `f`.
    fn bytes(f: &FileVersions) -> usize {
        [f.base, f.ours, f.theirs, f.merged]
            .iter()
            .map(|s| s.len())
            .sum()
    }

    #[test]
    fn a_versions_words_answer_like_searching_its_text() {
        let base = "import a.b\nrun = 1  # sys.modules run_all $run r\u{e9}run\n";
        let ours = "def rerun():\n    a.run(run, x2)\n";
        let src = [base, ours, base, ours];
        let analysis = analyze(Language::Python, Some("m.py"), src).unwrap();
        let names = [
            "",
            "a",
            "b",
            "run",
            "rerun",
            "run_all",
            "$run",
            "x",
            "x2",
            "sys",
            "sys.modules",
            "a.run",
            "r\u{e9}run",
            "absent",
        ];
        for v in [2, 0, 3, 1] {
            for name in names {
                // The empty name is in no check; it only takes the fallback.
                let want = mentions(src[v], name);
                assert_eq!(analysis.mentions(v, name), want, "{v}: {name:?}");
            }
        }
        let shared = |a: usize, b: usize| {
            let words = |v: usize| analysis.words[v].get().unwrap();
            Arc::ptr_eq(words(a), words(b))
        };
        assert!(shared(0, 2) && shared(1, 3) && !shared(0, 1));
    }

    #[test]
    fn kept_trees_fit_the_budget() {
        // (name, files as (path, bytes per version), budget, kept)
        type Case<'a> = (&'a str, &'a [(&'a str, usize)], usize, &'a [bool]);
        let cases: &[Case] = &[
            ("empty", &[], 10, &[]),
            ("exact fit", &[("a.py", 1), ("b.py", 2)], 12, &[true; 2]),
            ("one over", &[("a.py", 1), ("b.py", 2)], 11, &[true, false]),
            (
                "larger than the budget, then a small one",
                &[("a.py", 9), ("b.py", 1)],
                8,
                &[false, true],
            ),
            (
                "an unsupported language takes no budget",
                &[("a.xyz", 9), ("b.py", 1)],
                4,
                &[false, true],
            ),
            ("no budget", &[("a.py", 1), ("b.py", 0)], 0, &[false, true]),
            (
                "no limit",
                &[("a.py", 9), ("b.go", 9)],
                usize::MAX,
                &[true; 2],
            ),
        ];
        let text = "x".repeat(9);
        for (name, files, budget, want) in cases {
            let files: Vec<FileVersions> = files
                .iter()
                .map(|&(path, n)| FileVersions {
                    path,
                    base: &text[..n],
                    ours: &text[..n],
                    theirs: &text[..n],
                    merged: &text[..n],
                })
                .collect();
            assert_eq!(kept_trees(&files, *budget), *want, "{name}");
        }
    }

    #[test]
    fn each_fixture_gets_the_same_findings_with_any_tree_budget() {
        if !clock_off_or_rerun(
            "checks::parallel_tests::each_fixture_gets_the_same_findings_with_any_tree_budget",
        ) {
            return;
        }
        for (name, files) in &fixture_merges() {
            let v = versions(files);
            let all = check_merge_budget(&v, None, 1, usize::MAX);
            let half = v.iter().map(bytes).sum::<usize>() / 2;
            let mut runs = vec![(0, 1)];
            // One file is always analyzed on this thread, and half its size
            // keeps as little as nothing does.
            if v.len() > 1 {
                runs.extend([(0, 4), (half, 1), (half, 4), (usize::MAX, 4)]);
            }
            for (budget, threads) in runs {
                assert_eq!(
                    check_merge_budget(&v, None, threads, budget),
                    all,
                    "{name}: budget {budget}, {threads} threads"
                );
            }
        }
    }

    #[test]
    fn all_fixtures_as_one_merge_get_the_same_findings_with_any_tree_budget() {
        if !clock_off_or_rerun(
            "checks::parallel_tests::all_fixtures_as_one_merge_get_the_same_findings_with_any_tree_budget",
        ) {
            return;
        }
        let files: Vec<Fixture> = fixture_merges()
            .into_iter()
            .flat_map(|(_, files)| files)
            .collect();
        let v = versions(&files);
        let all = check_merge_budget(&v, None, 1, usize::MAX);
        assert!(all.len() > 10, "{all:#?}");
        let half = v.iter().map(bytes).sum::<usize>() / 2;
        // With every tree kept, the serial and parallel test above covers threads.
        for (budget, threads) in [(0, 1), (half, 4)] {
            let peak = reparsed::peak_of(|| {
                let got = check_merge_budget(&v, None, threads, budget);
                assert_eq!(got, all, "budget {budget}, {threads} threads");
            });
            assert_reparsed_bound(&v, budget, peak);
        }
    }

    /// `peak` re-parsed bytes, with a `budget` that drops some trees, are
    /// those of about one file at a time.
    fn assert_reparsed_bound(v: &[FileVersions], budget: usize, peak: usize) {
        let largest = v.iter().map(bytes).max().unwrap_or(0);
        assert!(
            peak <= 2 * largest,
            "budget {budget}: {peak} bytes re-parsed at once, largest file {largest}"
        );
        assert!(peak > 0, "budget {budget}: nothing was parsed again");
    }

    /// `n` files of each of Python, Rust, Go and TypeScript, about the same
    /// size, with changes that take the cross-file checks past their early
    /// exits: a new parameter, a new required trait item and enum variant,
    /// a removed interface method and enum member, imported decorators, a
    /// class of an interface in another file.
    fn wide_merge(n: usize) -> Vec<Fixture> {
        let mut files = Vec::new();
        let mut add = |path: String, text: &dyn Fn(bool, bool) -> String| {
            // Ours changes the definition, theirs adds the use.
            let v = [(false, false), (true, false), (false, true), (true, true)];
            files.push((path, v.map(|(ours, theirs)| text(ours, theirs))));
        };
        let when = |on: bool, text: &str| if on { text.to_string() } else { String::new() };
        add("app/deco.py".into(), &|_, _| {
            "from functools import wraps\n\n\ndef logged(fn):\n    @wraps(fn)\n    def inner(*args, **kwargs):\n        \
             return fn(*args, **kwargs)\n    return inner\n"
                .into()
        });
        for i in 0..n {
            add(format!("app/m{i}.py"), &|ours, theirs| {
                format!(
                    "from .deco import logged\n\n\n@logged\ndef f{i}(a{}):\n    return a\n\n\n\
                     def g{i}():\n    return f{i}(1{})\n{}",
                    when(ours, ", b"),
                    when(ours, ", 2"),
                    when(theirs, &format!("\n\ndef h{i}():\n    return f{i}(a=2)\n")),
                )
            });
            add(format!("src/m{i}.rs"), &|ours, theirs| {
                format!(
                    "pub trait T{i} {{\n    fn a(&self);\n{}}}\n\npub enum E{i} {{\n    A,\n{}}}\n{}",
                    when(ours, "    fn b(&self);\n"),
                    when(ours, "    B,\n"),
                    when(
                        theirs,
                        &format!(
                            "\nstruct S;\nimpl T{i} for S {{\n    fn a(&self) {{}}\n}}\n\n\
                             fn m(e: E{i}) -> u8 {{\n    match e {{\n        E{i}::A => 1,\n    }}\n}}\n"
                        )
                    ),
                )
            });
            add(format!("p{i}/a.go"), &|ours, theirs| {
                format!(
                    "package p{i}\n\ntype I interface {{\n\tA()\n{}}}\n\n\
                     func F(a int{}) int {{\n\treturn a\n}}\n{}",
                    when(ours, "\tB()\n"),
                    when(ours, ", b int"),
                    when(
                        theirs,
                        "\ntype S struct{}\n\nfunc (S) A() {}\n\nvar _ I = S{}\n\nvar x = F(1)\n"
                    ),
                )
            });
            add(format!("web/m{i}.ts"), &|ours, theirs| {
                format!(
                    "export enum E{i} {{ A, {}C }}\nexport const K{i} = {{ a: 1{} }};\n\
                     export function f{i}(a: number{}) {{\n  return a;\n}}\n{}",
                    when(!ours, "B, "),
                    when(!ours, ", b: 2"),
                    when(ours, ", b: number"),
                    when(
                        theirs,
                        &format!("export const u = [E{i}.B, K{i}.b, f{i}(1)];\n")
                    ),
                )
            });
            add(format!("web/i{i}.ts"), &|ours, _| {
                format!(
                    "export interface Shape{i} {{\n  a(): void;\n{}}}\n",
                    when(ours, "  b(): void;\n"),
                )
            });
            add(format!("web/t{i}.ts"), &|_, theirs| {
                format!(
                    "import {{ Shape{i} }} from './i{i}';\n{}",
                    when(
                        theirs,
                        &format!("\nexport class Impl{i} implements Shape{i} {{\n  a() {{}}\n}}\n")
                    ),
                )
            });
        }
        files
    }

    /// Fails if a check holds the trees of many files at once.
    #[test]
    fn a_wide_merge_holds_few_trees() {
        if !clock_off_or_rerun("checks::parallel_tests::a_wide_merge_holds_few_trees") {
            return;
        }
        let files = wide_merge(60);
        let v = versions(&files);
        let total: usize = v.iter().map(bytes).sum();
        let all = check_merge_budget(&v, Some(&Empty), 1, usize::MAX);
        for (ext, kind) in [
            ("py", FindingKind::ArityMismatch),
            ("rs", FindingKind::MissingField),
            ("go", FindingKind::MissingField),
            ("go", FindingKind::ArityMismatch),
            ("ts", FindingKind::BrokenReference),
            ("ts", FindingKind::ArityMismatch),
        ] {
            let found =
                |f: &Finding| f.kind == kind && f.path.as_ref().is_some_and(|p| p.ends_with(ext));
            assert!(all.iter().any(found), "no {kind:?} in a .{ext} file");
        }
        let implements = |f: &Finding| {
            f.kind == FindingKind::MissingField
                && f.path.as_ref().is_some_and(|p| p.ends_with(".ts"))
                && f.message.contains("which implements it")
        };
        assert!(all.iter().any(implements), "no class lacks a member");
        for budget in [0, total / 4] {
            let keep = kept_trees(&v, budget);
            let analyses = analyze_files(&v, &keep, 4);
            let kept: usize = analyses
                .iter()
                .flatten()
                .flat_map(|a| a.trees.iter().zip(a.src))
                .filter(|(tree, _)| tree.is_some())
                .map(|(_, src)| src.len())
                .sum();
            assert!(kept <= budget, "{kept} bytes kept, budget {budget}");
            assert!(kept >= budget / 2, "{kept} bytes kept, budget {budget}");
            drop(analyses);
            let peak = reparsed::peak_of(|| {
                assert_eq!(check_merge_budget(&v, Some(&Empty), 4, budget), all);
            });
            assert_reparsed_bound(&v, budget, peak);
        }
    }

    #[test]
    fn small_or_single_file_merges_stay_on_the_calling_thread() {
        let one = [FileVersions {
            path: "a.py",
            base: "x = 1\n",
            ours: "x = 2\n",
            theirs: "x = 1\n",
            merged: "x = 2\n",
        }];
        assert_eq!(analysis_threads(&one), 1);
        let two = [
            one[0],
            FileVersions {
                path: "b.py",
                ..one[0]
            },
        ];
        assert_eq!(analysis_threads(&two), 1, "a few bytes in all");
        let big = "def f():\n    return 1\n".repeat(1000);
        let big_files = [
            FileVersions {
                path: "a.py",
                base: &big,
                ours: &big,
                theirs: &big,
                merged: &big,
            },
            FileVersions {
                path: "b.md",
                base: &big,
                ours: &big,
                theirs: &big,
                merged: &big,
            },
        ];
        assert_eq!(analysis_threads(&big_files), 1, "one parsable file");
        let empty: [FileVersions; 0] = [];
        assert!(analyze_files(&empty, &[], 4).is_empty());
    }

    #[test]
    fn analysis_load_guard_uses_all_available_cores() {
        let workers = |load| crate::parse::with_load_average(load, || analysis_workers(2, 4));
        assert_eq!(workers(Some(4.0)), 1);
        assert_eq!(workers(Some(8.0)), 1);
        assert_eq!(workers(Some(3.9)), 2);
        assert_eq!(workers(None), 2);
        assert_eq!(workers(Some(f64::NAN)), 2);
    }

    /// Timing for the PR: `cargo test -p yonk-core --release
    /// parallel_timing -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn parallel_timing() {
        let files: Vec<(String, [String; 4])> = fixture_merges()
            .into_iter()
            .flat_map(|(_, files)| files)
            .collect();
        let v = versions(&files);
        let bytes: usize = files
            .iter()
            .map(|(_, f)| f.iter().map(String::len).sum::<usize>())
            .sum();
        let threads = analysis_threads(&v);
        for (label, t) in [("serial", 1), ("parallel", threads)] {
            let runs = 10;
            let mut best = std::time::Duration::MAX;
            for _ in 0..runs {
                let start = std::time::Instant::now();
                let n = check_merge_threads(&v, None, t).len();
                best = best.min(start.elapsed());
                assert!(n > 0);
            }
            println!(
                "{label}: {} files, {bytes} bytes, {t} threads: best of {runs} {best:?}",
                v.len()
            );
        }
    }
}

/// A removed Go import still used as the package of a type (bead yonk-mofj4).
#[cfg(test)]
mod go_type_use_tests {
    use super::*;
    use crate::line::merge_lines;
    use crate::{merge_files, MergeOptions, MergeOutcome};

    /// Each way to add a use of `codec` that is only a type.
    const ADDITIONS: [&str; 6] = [
        "var x codec.T\n",
        "func h(c codec.T) {}\n",
        "func h() codec.T { panic(0) }\n",
        "type S struct {\n\tc codec.T\n}\n",
        "type S struct {\n\tcodec.T\n}\n",
        "var x = codec.T{}\n",
    ];
    const W: &str = "func w() { codec.R() }\n";
    const CODEC: &str = "\"x/codec\"";
    const SHADOW: &str = "func shadow(codec func(int)) { codec(1) }\n";

    /// Imports of `fmt` and each of `specs`, in a block or one by one.
    fn imports(grouped: bool, specs: &[&str]) -> String {
        let all = std::iter::once("\"fmt\"").chain(specs.iter().copied());
        if grouped {
            let lines: String = all.map(|s| format!("\t{s}\n")).collect();
            format!("import (\n{lines})\n")
        } else {
            all.map(|s| format!("import {s}\n")).collect()
        }
    }

    /// Functions neither side touches.
    fn untouched() -> String {
        (0..3)
            .map(|i| format!("\nfunc f{i}() {{\n\tfmt.Println({i})\n\tfmt.Print({i})\n}}\n"))
            .collect()
    }

    /// A file with `w` last, so `add` comes right after it (adjacent), or
    /// first, with [`untouched`] functions between them (distant).
    fn file(distant: bool, imports: &str, w: &str, add: &str) -> String {
        if distant {
            format!("package p\n\n{imports}\n{w}{}\n{add}", untouched())
        } else {
            format!("package p\n\n{imports}\nfunc f() {{ fmt.Println() }}\n\n{w}{add}")
        }
    }

    fn merge(b: &str, o: &str, t: &str) -> MergeOutcome {
        merge_files(Path::new("x.go"), b, o, t, &MergeOptions::default()).unwrap()
    }

    /// Merge in both side orders; `f` checks each outcome.
    fn both(b: &str, removed: &str, added: &str, f: impl Fn(MergeOutcome)) {
        f(merge(b, removed, added));
        f(merge(b, added, removed));
    }

    fn git_is_clean(b: &str, o: &str, t: &str) -> bool {
        merge_lines(b, o, t, &Default::default()).is_clean()
    }

    #[test]
    fn a_type_use_of_a_removed_import_conflicts() {
        for add in ADDITIONS {
            for distant in [false, true] {
                for grouped in [false, true] {
                    let with = imports(grouped, &[CODEC]);
                    let base = file(distant, &with, W, "");
                    let removed = file(distant, &imports(grouped, &[]), "", "");
                    let added = file(distant, &with, W, add);
                    if distant {
                        assert!(git_is_clean(&base, &removed, &added), "{add}");
                        assert!(git_is_clean(&base, &added, &removed), "{add}");
                    }
                    both(&base, &removed, &added, |r| {
                        assert!(
                            r.conflicts() > 0,
                            "distant {distant}, grouped {grouped}:\n{}",
                            r.text()
                        );
                    });
                }
            }
        }
    }

    /// The package clause is no use of the name, and a parameter of that
    /// name on the removing side doesn't hide the break.
    #[test]
    fn the_package_clause_and_a_shadow_do_not_hide_it() {
        for add in ADDITIONS {
            for grouped in [false, true] {
                let with = imports(grouped, &[CODEC]);
                let make = |imports: &str, w: &str, add: &str| {
                    file(true, imports, &format!("{w}{SHADOW}"), add).replacen(
                        "package p",
                        "package codec",
                        1,
                    )
                };
                let base = make(&with, W, "");
                let removed = make(&imports(grouped, &[]), "", "");
                let added = make(&with, W, add);
                both(&base, &removed, &added, |r| {
                    assert!(r.conflicts() > 0, "grouped {grouped}:\n{}", r.text());
                });
            }
        }
    }

    #[test]
    fn a_kept_or_replaced_import_stays_clean() {
        for add in ADDITIONS {
            for grouped in [false, true] {
                let with = imports(grouped, &[CODEC]);
                let base = file(true, &with, W, "");
                let added = file(true, &with, W, add);
                for (spec, w) in [(CODEC, ""), ("codec \"y/codec2\"", W)] {
                    let removed = file(true, &imports(grouped, &[spec]), w, "");
                    both(&base, &removed, &added, |r| {
                        assert_eq!(r.conflicts(), 0, "{}", r.text());
                        assert!(r.text().contains(spec), "{}", r.text());
                        assert!(r.text().contains(add), "{}", r.text());
                    });
                }
            }
        }
    }

    /// `x/go-codec` still binds `codec`, which only the removing side's own
    /// type use shows.
    #[test]
    fn a_name_the_removing_side_still_uses_as_a_type_stays_clean() {
        for add in ADDITIONS {
            for grouped in [false, true] {
                let with = imports(grouped, &[CODEC]);
                let own = "var y codec.T\n";
                let base = file(true, &with, own, "");
                let moved = file(true, &imports(grouped, &["\"x/go-codec\""]), own, "");
                let added = file(true, &with, own, add);
                both(&base, &moved, &added, |r| {
                    assert_eq!(r.conflicts(), 0, "{}", r.text());
                });
            }
        }
    }

    fn broken(b: &str, o: &str, t: &str, merged: &str) -> Vec<(String, Option<MergeSide>)> {
        check(Language::Go, b, o, t, merged)
            .into_iter()
            .filter(|f| f.kind == FindingKind::BrokenReference)
            .map(|f| (f.symbol, f.side))
            .collect()
    }

    #[test]
    fn check_reports_the_type_use() {
        for add in ADDITIONS {
            let with = imports(true, &[CODEC]);
            let without = imports(true, &[]);
            let base = file(false, &with, W, "");
            let removed = file(false, &without, "", "");
            let added = file(false, &with, W, add);
            let merged = file(false, &without, "", add);
            let by = |side| vec![("codec".to_string(), Some(side))];
            assert_eq!(
                broken(&base, &removed, &added, &merged),
                by(MergeSide::Ours)
            );
            assert_eq!(
                broken(&base, &added, &removed, &merged),
                by(MergeSide::Theirs)
            );
        }
    }

    /// The package of a type is never a deleted method of the same name.
    #[test]
    fn check_does_not_blame_a_deleted_method() {
        let with = imports(true, &[CODEC]);
        let method = "type S int\n\nfunc (s S) codec() {}\n";
        let base = file(false, &with, &format!("{W}{method}"), "");
        let ours = file(false, &with, &format!("{W}type S int\n"), "");
        let theirs = file(false, &with, &format!("{W}{method}"), ADDITIONS[0]);
        let merged = file(false, &with, &format!("{W}type S int\n"), ADDITIONS[0]);
        assert_eq!(broken(&base, &ours, &theirs, &merged), []);
        assert_eq!(broken(&base, &theirs, &ours, &merged), []);
    }
}

#[cfg(test)]
mod repo_files_tests {
    use super::*;

    #[test]
    fn listings_are_unknown_by_default() {
        struct ReadOnly;
        impl RepoFiles for ReadOnly {
            fn read(&self, paths: &[String]) -> Vec<Option<String>> {
                vec![None; paths.len()]
            }
        }
        for dir in ["", "a"] {
            assert_eq!(ReadOnly.files_in(dir), None, "{dir:?}");
            assert_eq!(ReadOnly.files_under(dir), None, "{dir:?}");
        }
    }

    #[test]
    fn a_path_is_in_or_under_a_directory() {
        for (path, dir, is_in, is_under) in [
            ("x", "", true, true),
            ("a/x", "", false, true),
            ("a/x", "a", true, true),
            ("a/b/x", "a", false, true),
            ("a/b/x", "a/b", true, true),
            ("a/b/x", "b", false, false),
            ("ab/x", "a", false, false),
            ("a/x", "ab", false, false),
            ("a", "a", false, false),
            ("x", "a", false, false),
        ] {
            assert_eq!(is_in_dir(path, dir), is_in, "{path:?} in {dir:?}");
            assert_eq!(is_under_dir(path, dir), is_under, "{path:?} under {dir:?}");
        }
    }

    #[test]
    fn a_submodule_hides_what_is_in_it_and_makes_deep_listings_above_it_unknown() {
        for (submodule, dir, shallow, deep) in [
            ("d/sub", "", false, true),
            ("d/sub", "d", false, true),
            ("d/sub", "d/sub", true, true),
            ("d/sub", "d/sub/x/y", true, true),
            ("d/sub", "d/subs", false, false),
            ("d/sub", "d/other", false, false),
            ("d/sub", "e", false, false),
            ("sub", "", false, true),
        ] {
            for (is_deep, want) in [(false, shallow), (true, deep)] {
                let got = submodule_hides(submodule, dir, is_deep);
                assert_eq!(got, want, "{submodule:?}, {dir:?}, deep: {is_deep}");
            }
        }
    }
}
