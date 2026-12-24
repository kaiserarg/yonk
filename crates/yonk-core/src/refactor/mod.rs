//! Recorded refactors (`yonk refactor`): rename a top-level function or
//! change its signature in one call that rewrites the definition and every
//! caller, and replay the same operation at merge time onto callers the
//! other branch added (bead epic "yonk refactor").
//!
//! The pieces:
//! - [`Op`]: the operation, small enough to record in a commit trailer
//!   ([`trailer`]) and replay later.
//! - [`plan`]: apply an operation to a set of files (the repository), all or
//!   nothing: any file in scope that can't be rewritten safely refuses the
//!   whole refactor, since a half-renamed function is a broken build.
//! - [`apply_to_file`]: apply an operation to one file, as the merge replay
//!   does ([`replay`]).
//!
//! Reference finding is syntactic (tree-sitter), per language family
//! (`ecma`, `python`, `go`, `rust`; the shared shape is in `scan`). It is
//! deliberately conservative: a file that also binds the name to something
//! else (a parameter, a local) is refused rather than guessed at.

mod ecma;
mod go;
mod project;
mod python;
pub mod replay;
mod rust;
mod scan;
mod signature;
pub mod trailer;

use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};

pub(crate) use crate::edit::{line_of, Splice};
use crate::Language;
pub(crate) use project::Project;
use scan::{ScanError, Target};

/// A refactor operation on one top-level function.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum Op {
    /// Rename `symbol`, defined in `file`, to `to`, with every reference.
    Rename {
        file: String,
        symbol: String,
        to: String,
        /// Modules that re-export `symbol` under its own name, filled in
        /// by [`plan`] (see [`Op::via`]).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        via: Vec<String>,
    },
    /// Change the parameters of `symbol`, defined in `file`, and rewrite the
    /// arguments of every call to match. Changes apply in order, each to the
    /// list the previous one left.
    Signature {
        file: String,
        symbol: String,
        changes: Vec<SigChange>,
        /// As for [`Op::Rename`].
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        via: Vec<String>,
    },
}

/// One change to a parameter list. Indexes count parameters from 0, as the
/// list stands when the change applies (Python's `self`/`cls` included for
/// methods, which this version does not refactor).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "kebab-case")]
pub enum SigChange {
    /// Insert the parameter declared as `param` (`ctx context.Context`,
    /// `ctx: Context`, `ctx`) at `index`; every call passes `arg` there.
    Add {
        index: usize,
        param: String,
        arg: String,
    },
    /// Remove the parameter at `index` and the argument passed for it.
    /// `name` is the parameter's name, filled in by [`plan`] from the
    /// definition, so a keyword argument (`f(verbose=True)`) is found too.
    Remove {
        index: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// Remove the rest parameter at `index` (`...rest`, `*args`, `**kw`,
    /// `xs ...int`) and every argument it collects. [`plan`] records this in
    /// place of a [`SigChange::Remove`] that names one: a merge replay sees
    /// only the callers, so the operation has to say so.
    RemoveRest {
        index: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// The position in a call of the first argument it collects; `None`
        /// for Python's `**kw`, which collects keyword arguments.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        first_arg: Option<usize>,
    },
    /// Move the parameter at `from` to `to`, and the arguments with it.
    Move { from: usize, to: usize },
}

impl Op {
    /// The defining file.
    pub fn file(&self) -> &str {
        match self {
            Op::Rename { file, .. } | Op::Signature { file, .. } => file,
        }
    }

    /// The modules (repository-relative paths) that re-exported the
    /// function under its own name when the operation was planned: TS
    /// barrels, Python `__init__.py` files, Rust `pub use`. [`plan`] fills
    /// it in, so the recorded operation carries it and a merge replay
    /// ([`apply_to_file`]) rewrites files that import through one of them,
    /// though it sees one file at a time. Empty when there are none (and in
    /// trailers recorded before this field existed).
    pub fn via(&self) -> &[String] {
        match self {
            Op::Rename { via, .. } | Op::Signature { via, .. } => via,
        }
    }

    /// The same operation with `via` replaced.
    pub fn with_via(mut self, list: Vec<String>) -> Op {
        match &mut self {
            Op::Rename { via, .. } | Op::Signature { via, .. } => *via = list,
        }
        self
    }

    /// The function's name before the operation.
    pub fn symbol(&self) -> &str {
        match self {
            Op::Rename { symbol, .. } | Op::Signature { symbol, .. } => symbol,
        }
    }

    /// The function's name after the operation.
    pub fn result_name(&self) -> &str {
        match self {
            Op::Rename { to, .. } => to,
            Op::Signature { symbol, .. } => symbol,
        }
    }

    /// Reject operations that could not have come from `yonk refactor`:
    /// names that are not identifiers, absolute or escaping paths, an empty
    /// change list, and argument text that could break out of a call.
    pub fn validate(&self) -> Result<(), RefactorError> {
        let bad = |why: String| Err(RefactorError::BadOp(why));
        for file in std::iter::once(self.file()).chain(self.via().iter().map(String::as_str)) {
            if !is_repo_path(file) {
                return bad(format!("`{file}` is not a repository-relative path"));
            }
        }
        if !is_ident(self.symbol()) {
            return bad(format!("`{}` is not an identifier", self.symbol()));
        }
        match self {
            Op::Rename { symbol, to, .. } => {
                if !is_ident(to) {
                    return bad(format!("`{to}` is not an identifier"));
                }
                if symbol == to {
                    return bad("the new name is the old name".into());
                }
            }
            Op::Signature { changes, .. } => {
                if changes.is_empty() {
                    return bad("no signature changes given".into());
                }
                for c in changes {
                    if let SigChange::Add { param, arg, .. } = c {
                        if !balanced(param)
                            || !balanced(arg)
                            || param.trim().is_empty()
                            || arg.trim().is_empty()
                        {
                            return bad(format!(
                                "`{param}` / `{arg}` must be a non-empty, balanced parameter and argument"
                            ));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// A one-line summary (`rename src/lib.ts::foo -> bar`).
    pub fn summary(&self) -> String {
        match self {
            Op::Rename {
                file, symbol, to, ..
            } => format!("rename {file}::{symbol} -> {to}"),
            Op::Signature {
                file,
                symbol,
                changes,
                ..
            } => {
                let parts: Vec<String> = changes
                    .iter()
                    .map(|c| match c {
                        SigChange::Add { index, param, .. } => format!("add `{param}` at {index}"),
                        SigChange::Remove { index, name } => match name {
                            Some(n) => format!("remove `{n}`"),
                            None => format!("remove parameter {index}"),
                        },
                        SigChange::RemoveRest { index, name, .. } => match name {
                            Some(n) => format!("remove rest parameter `{n}`"),
                            None => format!("remove rest parameter {index}"),
                        },
                        SigChange::Move { from, to } => format!("move parameter {from} to {to}"),
                    })
                    .collect();
                format!("change signature of {file}::{symbol}: {}", parts.join(", "))
            }
        }
    }
}

/// A repository-relative, `/`-separated path that stays inside the
/// repository.
fn is_repo_path(file: &str) -> bool {
    !(file.is_empty()
        || file.starts_with('/')
        || file.split('/').any(|s| s == ".." || s.is_empty())
        || file.contains('\\'))
}

/// An identifier in every supported language (ASCII letters, digits, `_`,
/// `$`; not starting with a digit).
pub(crate) fn is_ident(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_' || c == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

/// Brackets and quotes balance, so the text can't close the call it's
/// spliced into.
fn balanced(s: &str) -> bool {
    let mut stack = Vec::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for c in s.chars() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' | '`' => quote = Some(c),
            '(' | '[' | '{' => stack.push(c),
            ')' | ']' | '}' => {
                let open = match c {
                    ')' => '(',
                    ']' => '[',
                    _ => '{',
                };
                if stack.pop() != Some(open) {
                    return false;
                }
            }
            '\n' | ';' => return false,
            _ => {}
        }
    }
    stack.is_empty() && quote.is_none()
}

/// Why a refactor was refused. Nothing is written when any file refuses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefactorError {
    /// The operation itself is malformed.
    BadOp(String),
    /// The language of `file` has no refactor support.
    Unsupported { file: String },
    /// The defining file isn't among the files, or has no single top-level
    /// function by that name.
    NoDefinition { file: String, symbol: String },
    /// A file in scope does not parse.
    Parse { file: String },
    /// The name is also bound to something else in `file`.
    Shadowed { file: String, line: usize },
    /// The new name is already bound in `file`.
    Collision {
        file: String,
        line: usize,
        name: String,
    },
    /// A use the refactor can't rewrite safely.
    CannotRewrite {
        file: String,
        line: usize,
        why: String,
    },
    /// The rewritten file no longer parses (a bug: please report it).
    Verify { file: String },
}

impl fmt::Display for RefactorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RefactorError::BadOp(why) => write!(f, "invalid refactor: {why}"),
            RefactorError::Unsupported { file } => {
                write!(f, "{file}: refactoring is supported for TypeScript, JavaScript, Python, Go and Rust")
            }
            RefactorError::NoDefinition { file, symbol } => {
                write!(f, "{file}: no single top-level function `{symbol}`")
            }
            RefactorError::Parse { file } => write!(f, "{file}: does not parse; fix it first"),
            RefactorError::Shadowed { file, line } => write!(
                f,
                "{file}:{line}: the name is also bound to something else here; rename it by hand"
            ),
            RefactorError::Collision { file, line, name } => {
                write!(
                    f,
                    "{file}:{line}: `{name}` is already defined or imported here"
                )
            }
            RefactorError::CannotRewrite { file, line, why } => write!(f, "{file}:{line}: {why}"),
            RefactorError::Verify { file } => {
                write!(
                    f,
                    "{file}: the rewritten file does not parse (yonk bug; nothing written)"
                )
            }
        }
    }
}

impl std::error::Error for RefactorError {}

/// One file of the repository, as [`plan`] reads it.
#[derive(Debug, Clone, Copy)]
pub struct SourceFile<'a> {
    /// Repository-relative, `/`-separated.
    pub path: &'a str,
    pub text: &'a str,
}

/// One rewritten file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileChange {
    pub path: String,
    pub new_text: String,
    /// Places rewritten (names renamed, parameter and argument lists edited).
    pub edits: usize,
}

/// The result of [`plan`]: the operation as recorded (with parameter names
/// filled in) and the files it rewrites, in input order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Plan {
    pub op: Op,
    pub changes: Vec<FileChange>,
}

/// Apply `op` across `files` (every file of the repository the caller
/// wants considered; files in languages without support are ignored, except
/// the defining file and the manifests of [`is_manifest_path`], which say how
/// imports resolve). All or nothing. The returned operation names the
/// re-exporting modules found ([`Op::via`]); any `via` given is ignored.
pub fn plan(files: &[SourceFile], op: &Op) -> Result<Plan, RefactorError> {
    op.validate()?;
    let op = &op.clone().with_via(Vec::new());
    let def =
        files
            .iter()
            .find(|f| f.path == op.file())
            .ok_or_else(|| RefactorError::NoDefinition {
                file: op.file().to_string(),
                symbol: op.symbol().to_string(),
            })?;
    let def_lang = lang_of(def.path).ok_or_else(|| RefactorError::Unsupported {
        file: def.path.to_string(),
    })?;
    // The defining file must define it: scan it first, and fill in the
    // parameter names a keyword argument may use.
    let project = Project::from_files(files);
    let def_scan = scan_file(def_lang, def, op, &[], &project)?.ok_or_else(|| no_def(op))?;
    let Some(params) = def_scan.params.as_ref() else {
        return Err(no_def(op));
    };
    let op = signature::name_params(op, params, def.text)?;
    // Scan every other file; one that re-exports the target under its
    // name (a barrel) is an extra defining module, so files importing from
    // it are in scope too. Rescan until no new re-exporter turns up.
    let others: Vec<(usize, Language)> = files
        .iter()
        .enumerate()
        .filter(|(_, f)| f.path != def.path)
        .filter_map(|(i, f)| Some((i, lang_of(f.path)?)))
        .filter(|(_, lang)| compatible(def_lang, *lang))
        .collect();
    let mut via: Vec<String> = Vec::new();
    let mut scans: Vec<Option<scan::Scan>> = vec![None; files.len()];
    loop {
        let mut grew = false;
        for &(i, lang) in &others {
            let f = &files[i];
            let scanned = scan_file(lang, f, &op, &via, &project)?;
            if scanned.as_ref().is_some_and(|s| s.reexports) && !via.iter().any(|v| v == f.path) {
                via.push(f.path.to_string());
                grew = true;
            }
            scans[i] = scanned;
        }
        if !grew {
            break;
        }
    }
    if let Some(i) = files.iter().position(|f| f.path == def.path) {
        scans[i] = Some(def_scan);
    }
    let op = op.with_via(via);
    let mut changes = Vec::new();
    for (f, s) in files.iter().zip(&scans) {
        let Some(s) = s else { continue };
        let Some(lang) = lang_of(f.path) else {
            continue;
        };
        if let Some((new_text, edits)) = rewrite(lang, f, &op, s)? {
            changes.push(FileChange {
                path: f.path.to_string(),
                new_text,
                edits,
            });
        }
    }
    Ok(Plan { op, changes })
}

/// Apply `op` to one file, as a merge replay does: `Ok(None)` when the file
/// is out of scope or has nothing to rewrite. Unlike [`plan`], the defining
/// file need not be present, and when `path` is the defining file but no
/// longer defines the symbol, nothing is rewritten. Imports through the
/// re-exporting modules the operation recorded ([`Op::via`]) are followed,
/// as [`plan`] followed them.
///
/// Without manifests, a path alias, a crate name from `Cargo.toml` or a Go
/// module path is not followed; [`apply_to_file_in`] takes them.
pub fn apply_to_file(op: &Op, path: &str, src: &str) -> Result<Option<String>, RefactorError> {
    apply_to_file_in(op, path, src, &Manifests::default())
}

/// [`apply_to_file`], resolving imports through the manifests of the
/// version of the repository `src` belongs to, as [`plan`] resolves them.
pub fn apply_to_file_in(
    op: &Op,
    path: &str,
    src: &str,
    manifests: &Manifests,
) -> Result<Option<String>, RefactorError> {
    op.validate()?;
    let (Some(lang), Some(def_lang)) = (lang_of(path), lang_of(op.file())) else {
        return Ok(None);
    };
    if !compatible(def_lang, lang) {
        return Ok(None);
    }
    let f = SourceFile { path, text: src };
    let Some(s) = scan_file(lang, &f, op, op.via(), &manifests.0)? else {
        return Ok(None);
    };
    Ok(rewrite(lang, &f, op, &s)?.map(|(text, _)| text))
}

/// The manifests of one version of the repository ([`is_manifest_path`]),
/// for [`apply_to_file_in`]: how a file there names another module.
/// [`Manifests::default`] knows none, which keeps each scanner's own
/// file-path rules.
#[derive(Debug, Default, Clone)]
pub struct Manifests(Project);

impl Manifests {
    /// From the files of one version of the repository: the manifests, with
    /// their text, and the supported source files, whose paths are enough
    /// (their text may be empty), so a path alias resolves to a file that
    /// exists. Other files are ignored. A manifest that does not parse is
    /// ignored too.
    pub fn from_files(files: &[SourceFile]) -> Manifests {
        Manifests(Project::from_files(files))
    }
}

fn no_def(op: &Op) -> RefactorError {
    RefactorError::NoDefinition {
        file: op.file().to_string(),
        symbol: op.symbol().to_string(),
    }
}

/// Whether `path` is in a language `yonk refactor` can rewrite (by
/// extension), so a caller can skip reading other files.
pub fn is_supported_path(path: &str) -> bool {
    lang_of(path).is_some()
}

/// Whether `path` is a manifest [`plan`] reads to resolve imports
/// (`tsconfig*.json`, `jsconfig*.json`, such as the `tsconfig.base.json` an
/// `extends` names, `Cargo.toml`, `go.mod`): a caller should pass these to
/// [`plan`] along with the supported source files.
pub fn is_manifest_path(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    matches!(name, "Cargo.toml" | "go.mod")
        || ((name.starts_with("tsconfig") || name.starts_with("jsconfig"))
            && name.ends_with(".json"))
}

/// The configs a `tsconfig` / `jsconfig` file at `path` (with contents
/// `text`) links to through `extends` and `references`, whatever their
/// names: for each entry, the repository paths it may name in the order tsc
/// tries them (the first that exists wins). A caller that passes only
/// [`is_manifest_path`] files to [`plan`] reads these too, so a base named
/// `configs/base.json` or one under `node_modules` is followed. Empty for a
/// file that is not JSON or does not parse.
pub fn tsconfig_links(path: &str, text: &str) -> Vec<Vec<String>> {
    if !path.ends_with(".json") {
        return Vec::new();
    }
    project::linked_configs(path, text)
}

pub(crate) fn lang_of(path: &str) -> Option<Language> {
    let lang = Language::from_path(Path::new(path))?;
    matches!(
        lang.name(),
        "typescript" | "tsx" | "javascript" | "python" | "go" | "rust"
    )
    .then_some(lang)
}

/// Files of these two languages can refer to each other's functions.
fn compatible(def: Language, other: Language) -> bool {
    let family = |l: Language| match l.name() {
        "typescript" | "tsx" | "javascript" => "ecma",
        n => n,
    };
    family(def) == family(other)
}

fn scan_file(
    lang: Language,
    f: &SourceFile,
    op: &Op,
    via: &[String],
    project: &Project,
) -> Result<Option<scan::Scan>, RefactorError> {
    let target = Target {
        def_path: op.file(),
        via,
        name: op.symbol(),
        new_name: match op {
            Op::Rename { to, .. } => Some(to),
            Op::Signature { .. } => None,
        },
        signature: matches!(op, Op::Signature { .. }),
        project,
    };
    scan::scan(lang, f.path, f.text, &target).map_err(|e| {
        let file = f.path.to_string();
        let line = |at: usize| line_of(f.text, at);
        match e {
            ScanError::Parse => RefactorError::Parse { file },
            ScanError::Shadowed(at) => RefactorError::Shadowed {
                line: line(at),
                file,
            },
            ScanError::Collision(at) => RefactorError::Collision {
                line: line(at),
                file,
                name: op.result_name().to_string(),
            },
            ScanError::NoDefinition => no_def(op),
            ScanError::Unsupported(at, why) => RefactorError::CannotRewrite {
                line: line(at),
                file,
                why: why.to_string(),
            },
        }
    })
}

/// The rewritten text of one scanned file and the number of edits, or
/// `None` when nothing changes. Verifies the result still parses.
fn rewrite(
    lang: Language,
    f: &SourceFile,
    op: &Op,
    s: &scan::Scan,
) -> Result<Option<(String, usize)>, RefactorError> {
    let mut splices: Vec<Splice> = Vec::new();
    // Rewritten names, parameter lists and calls (a composed outer call
    // counts its nested calls too).
    let mut edits = 0;
    match op {
        Op::Rename { to, .. } => {
            for r in &s.names {
                splices.push(Splice {
                    range: r.clone(),
                    text: to.clone(),
                });
            }
            edits = splices.len();
        }
        Op::Signature { changes, .. } => {
            if let Some(p) = &s.params {
                match signature::rewrite_params(f.text, p, changes) {
                    Ok(Some(sp)) => {
                        edits += 1;
                        splices.push(sp);
                    }
                    Ok(None) => {}
                    Err(why) => {
                        return Err(RefactorError::CannotRewrite {
                            file: f.path.to_string(),
                            line: line_of(f.text, p.inner.start),
                            why: why.to_string(),
                        })
                    }
                }
            }
            // Nested calls (`foo(a, foo(b))`): rewrite the inner calls first,
            // then each outer call over its arguments' rewritten text, so
            // its splice replaces (composes) the inner ones and no two
            // splices overlap. `done` holds the outermost splices so far.
            let mut order: Vec<&scan::List> = s.calls.iter().collect();
            order.sort_by_key(|c| (c.inner.len(), c.inner.start));
            order.dedup_by_key(|c| c.inner.clone());
            let mut done: Vec<Splice> = Vec::new();
            for call in order {
                let within = |sp: &Splice| {
                    call.inner.start <= sp.range.start && sp.range.end <= call.inner.end
                };
                let (inner, rest): (Vec<Splice>, Vec<Splice>) =
                    std::mem::take(&mut done).into_iter().partition(within);
                done = rest;
                match signature::rewrite_args_nested(lang, f.text, call, changes, &inner) {
                    Ok(Some(sp)) => {
                        edits += 1;
                        done.push(sp);
                    }
                    Ok(None) => done.extend(inner),
                    Err(why) => {
                        return Err(RefactorError::CannotRewrite {
                            file: f.path.to_string(),
                            line: line_of(f.text, call.inner.start),
                            why: why.to_string(),
                        })
                    }
                }
            }
            splices.extend(done);
        }
    }
    if splices.is_empty() {
        return Ok(None);
    }
    let out = apply_splices(f.text, splices).ok_or_else(|| RefactorError::Verify {
        file: f.path.to_string(),
    })?;
    if out == f.text {
        return Ok(None);
    }
    if crate::edit::verify(lang, &out).is_err() {
        return Err(RefactorError::Verify {
            file: f.path.to_string(),
        });
    }
    Ok(Some((out, edits)))
}

/// Apply non-overlapping splices with the shared [`crate::edit::apply`].
/// Identical splices (a scanner may report one range twice) apply once.
/// `None` if two overlap or one is out of bounds or off a char boundary.
pub(crate) fn apply_splices(src: &str, mut splices: Vec<Splice>) -> Option<String> {
    splices.sort_by_key(|s| (s.range.start, s.range.end));
    splices.dedup();
    crate::edit::apply(src, &splices).ok()
}

#[cfg(test)]
mod nested_tests;
#[cfg(test)]
mod reexport_tests;
