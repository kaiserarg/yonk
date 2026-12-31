//! Imports of npm packages the merged `package.json` no longer declares
//! (bead yonk-o8vv).
//!
//! nestjs/swagger 0b244611a479: one side replaced `lodash` with `es-toolkit`
//! in `package.json`; the other side added `import { cloneDeep } from
//! 'lodash'` to a source file. Each file merges on its own, so the import is
//! kept, the merged `package.json` lacks `lodash`, and `tsc` cannot find the
//! module. The code merge is faithful to both sides; the break is between
//! two files.
//!
//! The rule, per TypeScript or JavaScript file of the merge: a side added an
//! import of a package (`import .. from 'p'`, `export .. from 'p'`,
//! `require('p')`, `import('p')`, `import x = require('p')`), the merged
//! file keeps more of those imports than the other side has, a
//! `package.json` of the merge in the file's directory or above it declares
//! the package in that side's version, and no `package.json` there (in the
//! merge or, unchanged, in the repository) declares it in the merged
//! result. The finding is a [`FindingKind::BrokenReference`] to the package
//! name, blaming the other side when it removed the package from its
//! `package.json` (else the resolution of `package.json` dropped it).
//!
//! Declared means listed under `dependencies`, `devDependencies`,
//! `peerDependencies` or `optionalDependencies`. Relative and absolute
//! specifiers, `#imports` and `scheme:` specifiers (`node:fs`) name no
//! package. A `package.json` that does not parse as JSON (conflict
//! markers) makes the packages it governs unknown, and they are not
//! reported; so does a merged source file with a syntax error.
//!
//! Workspace roots also supply matched member names. Explicit TypeScript
//! type imports and re-exports may use DefinitelyTyped declarations.
//! Workspace discovery lists repository paths and batches member reads.
//! Cost: only `package.json` files are read up front, and only when one of
//! them lost a declaration that a side had does any source file's tree get
//! walked, once per version.

use super::{FileAnalysis, FileVersions, Finding, FindingKind, MergeSide, BASE, MERGED};
use crate::line::{ConflictStyle, DEFAULT_MARKER_SIZE, MAX_MARKER_SIZE};
use crate::Language;
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use tree_sitter::Node;

const MANIFEST: &str = "package.json";

/// The dependency sections that make a package importable.
const SECTIONS: [&str; 4] = [
    "dependencies",
    "devDependencies",
    "peerDependencies",
    "optionalDependencies",
];

#[derive(Clone, Default)]
struct Manifest {
    deps: BTreeSet<String>,
    name: Option<String>,
    workspace: Workspace,
}

/// Directory patterns of one npm workspace, relative to its manifest.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Workspace(Vec<(bool, crate::policy::Glob)>);

impl Workspace {
    /// Only roots with usable positive patterns require a tree listing.
    pub fn from_manifest(text: &str) -> Option<Self> {
        let workspace = declared(text)?.workspace;
        (!workspace.0.is_empty()).then_some(workspace)
    }

    /// Whether a repository manifest belongs to this root.
    pub fn includes(&self, root: &str, path: &str) -> bool {
        let (Some(root), Some(dir)) = (manifest_dir(root), manifest_dir(path)) else {
            return false;
        };
        self.matches(root, dir)
    }

    fn matches(&self, root: &str, dir: &str) -> bool {
        let relative = if root.is_empty() {
            dir
        } else {
            let Some(rest) = dir.strip_prefix(root).and_then(|s| s.strip_prefix('/')) else {
                return false;
            };
            rest
        };
        if dir
            .split('/')
            .any(|s| matches!(s, "" | "." | ".." | "node_modules"))
        {
            return false;
        }
        self.0
            .iter()
            .rev()
            .find(|(_, glob)| glob.matches(relative))
            .is_some_and(|(include, _)| *include)
    }
}

type Declared = [Option<Manifest>; 4];

pub(super) struct Manifests {
    dirs: HashMap<String, Declared>,
    member_loss: bool,
}

impl Manifests {
    pub(super) fn of(files: &[FileVersions]) -> Option<Self> {
        let mut dirs = HashMap::new();
        let mut lost = false;
        let mut member_loss = false;
        for f in files {
            let Some(dir) = manifest_dir(f.path) else {
                continue;
            };
            let versions = [f.base, f.ours, f.theirs, f.merged].map(declared);
            if let Some(merged) = &versions[MERGED] {
                for side in versions[1..3].iter().flatten() {
                    member_loss |=
                        !dir.is_empty() && side.name.is_some() && side.name != merged.name;
                    lost |= !side.deps.is_subset(&merged.deps)
                        || side.workspace != merged.workspace && !side.workspace.0.is_empty();
                }
            }
            dirs.insert(dir.to_owned(), versions);
        }
        (lost || member_loss).then_some(Self { dirs, member_loss })
    }

    pub(super) fn unchanged_wanted(&self, files: &[FileVersions]) -> Vec<String> {
        let mut wanted = BTreeSet::new();
        for f in files.iter().filter(|f| is_script(f.path)) {
            let dirs = ancestors(f.path);
            if self.member_loss || dirs.iter().any(|d| self.dirs.contains_key(*d)) {
                wanted.extend(
                    dirs.into_iter()
                        .filter(|d| !self.dirs.contains_key(*d))
                        .map(manifest_path),
                );
            }
        }
        wanted.into_iter().collect()
    }

    fn add_unchanged(&mut self, path: &str, text: &str) {
        if let Some(dir) = manifest_dir(path) {
            self.dirs.entry(dir.to_owned()).or_insert_with(|| {
                let manifest = declared(text);
                std::array::from_fn(|_| manifest.clone())
            });
        }
    }

    // Resolve members before walking scripts. Only their own names become
    // available at the root, never their dependencies.
    fn resolve(&mut self) {
        for v in 0..4 {
            let names: Vec<_> = self
                .dirs
                .iter()
                .filter_map(|(dir, versions)| {
                    Some((dir.clone(), versions[v].as_ref()?.name.clone()?))
                })
                .collect();
            for (root, versions) in &mut self.dirs {
                let Some(m) = &mut versions[v] else { continue };
                if !m.workspace.0.is_empty() {
                    for (dir, name) in &names {
                        if m.workspace.matches(root, dir) {
                            m.deps.insert(name.clone());
                        }
                    }
                }
            }
        }
    }
}

pub(super) fn missing_dependencies(
    mut manifests: Manifests,
    unchanged: &[(&str, Option<&str>)],
    repo: Option<&dyn super::RepoFiles>,
    files: &[FileAnalysis],
    out: &mut Vec<Finding>,
) {
    for &(path, text) in unchanged {
        if let Some(text) = text {
            manifests.add_unchanged(path, text);
        }
    }
    if let Some(repo) = repo {
        let ancestors_of_scripts: BTreeSet<_> = files
            .iter()
            .filter_map(|f| f.path)
            .filter(|p| is_script(p))
            .flat_map(ancestors)
            .collect();
        let roots: Vec<_> = manifests
            .dirs
            .iter()
            .filter(|(dir, _)| ancestors_of_scripts.contains(dir.as_str()))
            .flat_map(|(dir, versions)| {
                versions
                    .iter()
                    .flatten()
                    .filter(|m| !m.workspace.0.is_empty())
                    .map(move |m| (dir, &m.workspace))
            })
            .collect();
        if !roots.is_empty() {
            let paths: Vec<_> = repo
                .package_manifests()
                .into_iter()
                .filter(|p| {
                    manifest_dir(p).is_some_and(|dir| {
                        !manifests.dirs.contains_key(dir)
                            && roots.iter().any(|(root, w)| w.matches(root, dir))
                    })
                })
                .collect();
            if !paths.is_empty() {
                for (path, text) in paths.iter().zip(repo.read(&paths)) {
                    if let Some(text) = text {
                        manifests.add_unchanged(path, &text);
                    }
                }
            }
        }
    }
    manifests.resolve();
    for f in files {
        let mut found = Vec::new();
        file_missing(&manifests, f, &mut found);
        out.extend(found.into_iter().map(|(finding, _, _)| finding));
    }
}

fn file_missing(
    manifests: &Manifests,
    f: &FileAnalysis,
    out: &mut Vec<(Finding, MergeSide, bool)>,
) {
    let Some(path) = f.path.filter(|p| is_script(p)) else {
        return;
    };
    let governing: Vec<_> = ancestors(path)
        .into_iter()
        .filter_map(|d| manifests.dirs.get(d))
        .collect();
    let has = |v: usize, pkg: &str| {
        governing
            .iter()
            .any(|d| d[v].as_ref().is_some_and(|m| m.deps.contains(pkg)))
    };
    if governing.iter().any(|d| d[MERGED].is_none())
        || !governing.iter().any(|d| {
            d[1..3]
                .iter()
                .flatten()
                .any(|m| m.deps.iter().any(|p| !has(MERGED, p)))
        })
    {
        return;
    }
    let Some(imports) = import_counts(f) else {
        return;
    };
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (y, x) = (side.version(), side.other().version());
        for &(pkg, type_only) in imports[y].keys().collect::<BTreeSet<_>>() {
            let n = |v: usize| imports[v].get(&(pkg, type_only)).copied().unwrap_or(0);
            if n(y) <= n(BASE) || n(MERGED) <= n(x) || has(MERGED, pkg) {
                continue;
            }
            let types = type_only
                .then(|| format!("@types/{}", pkg.trim_start_matches('@').replace('/', "__")));
            if types.as_deref().is_some_and(|t| has(MERGED, t)) {
                continue;
            }
            let providers = [Some(pkg), types.as_deref()];
            let mut candidates = providers.into_iter().flatten().filter(|p| has(y, p));
            // A replacement on the other side means the resolution dropped
            // the last provider, even if the original declaration disappeared.
            let removed_provider = candidates.clone().find(|p| {
                has(BASE, p)
                    && !providers.iter().flatten().any(|q| has(x, q))
                    && governing.iter().all(|d| d[x].is_some())
            });
            let Some(provider) = removed_provider.or_else(|| candidates.next()) else {
                continue;
            };
            let removed = removed_provider.is_some();
            let extra = n(MERGED) - n(x);
            let imports = if extra == 1 { "an import" } else { "imports" };
            let message = if provider != pkg {
                if removed {
                    format!("{} removed `{provider}` from package.json, but {} added {imports} of `{pkg}` that the merge kept",side.other().name(),side.name())
                } else {
                    format!(
                        "{} added {imports} of `{pkg}`, but the merge dropped `{provider}`",
                        side.name()
                    )
                }
            } else if removed {
                format!(
                    "{} removed `{pkg}` from package.json, but {} added {imports} of it \
                     that the merge kept",
                    side.other().name(),
                    side.name(),
                )
            } else {
                format!(
                    "{} added {imports} of `{pkg}` and declared it in package.json, but \
                     the merged package.json does not declare it",
                    side.name(),
                )
            };
            let finding = Finding {
                path: Some(path.to_string()),
                kind: FindingKind::BrokenReference,
                symbol: pkg.to_string(),
                side: removed.then_some(side.other()),
                message,
            };
            out.push((finding, side, type_only));
        }
    }
}

/// An import the merge driver must not report clean (bead yonk-jmjg): a
/// finding of `missing_dependencies` for one script, the side that added
/// the import, and where the package's imports sit in the merged text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingImport {
    pub finding: Finding,
    /// The side whose new code imports the package.
    pub added_by: MergeSide,
    /// Byte ranges, in the merged script, of its imports of the package.
    pub ranges: Vec<Range<usize>>,
}

/// A line that may import an npm package. Split imports use both their
/// introducing line and quoted specifier line as their identity, so an
/// ordinary string on an otherwise identical line does not hide a new import.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ImportCandidate<'a> {
    Line(&'a str),
    Split {
        context: &'a str,
        specifier: &'a str,
    },
}

/// What a continued import needs on the next non-comment line.
#[derive(Debug, Clone, Copy)]
enum PendingImport {
    Specifier,
    OpenParen,
    SpecifierOrOpenParen,
}

/// Candidate import lines in `script`, including a quoted specifier on a
/// line after `from`, `require(`, `import(` or a bare `import`. Blank lines
/// and comments do not end a continuation; unrelated code does.
fn import_candidates(script: &str) -> Vec<ImportCandidate<'_>> {
    let mut out = Vec::new();
    let mut pending: Option<(&str, PendingImport)> = None;
    let mut in_block_comment = false;
    for line in script.lines() {
        // The raw-line rule is unconditional, so comment tracking (which can
        // be misled by a regex or template literal) only ever adds candidates.
        if line.contains(['\'', '"', '`'])
            && (line.contains("from") || line.contains("require") || line.contains("import"))
        {
            out.push(ImportCandidate::Line(line));
        }
        let code = without_comments(line, &mut in_block_comment);
        // A regex or template can look like an unterminated block comment.
        // Keep checking raw lines even when comment stripping hides code.
        let raw = line.trim();
        let trimmed = code.trim();
        if let Some((context, next)) = pending {
            let wants_specifier = matches!(
                next,
                PendingImport::Specifier | PendingImport::SpecifierOrOpenParen
            );
            if wants_specifier && (starts_with_quote(raw) || starts_with_quote(trimmed)) {
                out.push(ImportCandidate::Split {
                    context,
                    specifier: line,
                });
                pending = None;
                continue;
            }
            let wants_open = matches!(
                next,
                PendingImport::OpenParen | PendingImport::SpecifierOrOpenParen
            );
            if wants_open {
                if let Some(rest) = trimmed.strip_prefix('(').or_else(|| raw.strip_prefix('(')) {
                    let rest = rest.trim_start();
                    if rest.is_empty() {
                        pending = Some((context, PendingImport::Specifier));
                        continue;
                    }
                    if starts_with_quote(rest) {
                        out.push(ImportCandidate::Split {
                            context,
                            specifier: line,
                        });
                        pending = None;
                        continue;
                    }
                }
            }
            if !raw.is_empty() && !trimmed.is_empty() {
                pending = None;
            }
        }
        if let Some(next) = import_continuation(trimmed).or_else(|| import_continuation(raw)) {
            pending = Some((line, next));
        }
    }
    out
}

/// The continuation introduced by a line without a quoted specifier.
fn import_continuation(code: &str) -> Option<PendingImport> {
    let code = code.trim_end();
    if let Some(before_open) = code.strip_suffix('(') {
        let before_open = before_open.trim_end();
        if ends_with_word(before_open, "require") || ends_with_word(before_open, "import") {
            return Some(PendingImport::Specifier);
        }
    }
    if ends_with_word(code, "from") {
        Some(PendingImport::Specifier)
    } else if ends_with_word(code, "require") {
        Some(PendingImport::OpenParen)
    } else if ends_with_word(code, "import") {
        Some(PendingImport::SpecifierOrOpenParen)
    } else {
        None
    }
}

fn ends_with_word(code: &str, word: &str) -> bool {
    let Some(prefix) = code.strip_suffix(word) else {
        return false;
    };
    !prefix
        .chars()
        .next_back()
        .is_some_and(|c| c == '.' || c.is_alphanumeric() || c == '_' || c == '$')
}

fn starts_with_quote(code: &str) -> bool {
    code.chars()
        .next()
        .is_some_and(|c| matches!(c, '\'' | '"' | '`'))
}

/// `line` with JavaScript comments removed, carrying block comments across
/// lines. Strings are retained (including comment-like text inside them).
fn without_comments<'a>(line: &'a str, in_block_comment: &mut bool) -> Cow<'a, str> {
    if !*in_block_comment && !line.contains("//") && !line.contains("/*") {
        return Cow::Borrowed(line);
    }
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    let mut quote = None;
    while let Some(c) = chars.next() {
        if *in_block_comment {
            if c == '*' && chars.peek() == Some(&'/') {
                chars.next();
                *in_block_comment = false;
                out.push(' ');
            }
            continue;
        }
        if let Some(q) = quote {
            out.push(c);
            if c == '\\' {
                if let Some(escaped) = chars.next() {
                    out.push(escaped);
                }
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '\'' | '"' | '`' => {
                quote = Some(c);
                out.push(c);
            }
            '/' if chars.peek() == Some(&'/') => break,
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                *in_block_comment = true;
                out.push(' ');
            }
            _ => out.push(c),
        }
    }
    Cow::Owned(out)
}

/// Whether ours or theirs may add an import of an npm package to the
/// script at repo path `path`: a line scan, so the merge driver reads no
/// `package.json` for the common merge that adds none. A side's candidate
/// that it holds more often than base counts. Candidates retain the
/// existing quoted single-line detection and pair the introducing and
/// quoted lines of split imports. `false` for a file that is not JavaScript
/// or TypeScript.
pub fn may_add_package_import(path: &str, base: &str, ours: &str, theirs: &str) -> bool {
    if !is_script(path) {
        return false;
    }
    let mut in_base = HashMap::new();
    for candidate in import_candidates(base) {
        *in_base.entry(candidate).or_insert(0) += 1;
    }
    [ours, theirs].iter().any(|side| {
        let mut seen = HashMap::new();
        import_candidates(side).into_iter().any(|candidate| {
            let n = seen.entry(candidate).or_insert(0);
            *n += 1;
            *n > in_base.get(&candidate).copied().unwrap_or(0)
        })
    })
}

/// The `package.json` paths that may govern the script at `path`: one in
/// its directory and in each above it, nearest first.
pub fn manifest_paths(path: &str) -> Vec<String> {
    ancestors(path).into_iter().map(manifest_path).collect()
}

/// `missing_dependencies` for one script of a merge, for the merge
/// driver, which sees one file at a time (bead yonk-jmjg). `manifests`
/// holds every `package.json` of [`manifest_paths`] and matching workspace
/// members in each version
/// (empty where a version lacks it), changed by the merge or not: an
/// unchanged one that still declares the package (a workspace root) clears
/// the finding. `None` when the script's versions cannot be analyzed (too
/// large, or one does not parse) while a manifest lost a package a side
/// declares: the caller cannot tell, so must not trust a clean result.
/// Each version is parsed only when a manifest lost such a package.
pub fn script_missing_imports(
    script: &FileVersions,
    manifests: &[FileVersions],
) -> Option<Vec<MissingImport>> {
    let Some(mut m) = Manifests::of(manifests) else {
        return Some(Vec::new());
    };
    let f = super::analyze_file(script, true)?;
    let mut found = Vec::new();
    m.resolve();
    file_missing(&m, &f, &mut found);
    Some(
        found
            .into_iter()
            .map(|(finding, added_by, type_only)| {
                let ranges = import_ranges(&f, &finding.symbol, type_only);
                MissingImport {
                    finding,
                    added_by,
                    ranges,
                }
            })
            .collect(),
    )
}

/// Byte ranges of the imports of `pkg` in the merged version of `f`.
fn import_ranges(f: &FileAnalysis, pkg: &str, type_only: bool) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let (Some(tree), src) = (f.tree(MERGED), f.src[MERGED]) else {
        return out;
    };
    super::walk(&tree, |node| {
        if specifier(node, src, f.lang) == Some((pkg, type_only)) {
            out.push(node.byte_range());
        }
    });
    out
}

/// `merged` with each line that holds one of `imports` put in a conflict
/// (bead yonk-jmjg): the side that added the import keeps the lines, the
/// other side's section is empty, so resolving it is choosing whether the
/// import stays. Markers are written as the line merge writes them
/// (`ours`, `base`, `theirs` labels; a `|||||||` section, empty, for diff3
/// and zdiff3). Lines of one import, and touching ones, form one block.
/// Returns the text and the number of conflict blocks (0: no range).
pub fn conflict_imports(
    merged: &str,
    imports: &[MissingImport],
    style: ConflictStyle,
    marker_size: usize,
) -> (String, usize) {
    let size = match marker_size {
        0 => DEFAULT_MARKER_SIZE,
        n => n.min(MAX_MARKER_SIZE),
    };
    // Whole lines, with the side that added them (`None`: both did).
    let mut spans: Vec<(usize, usize, Option<MergeSide>)> = Vec::new();
    for imp in imports {
        for r in &imp.ranges {
            if r.start > r.end || r.end > merged.len() {
                continue;
            }
            let start = merged[..r.start].rfind('\n').map_or(0, |i| i + 1);
            let end = merged[r.end..]
                .find('\n')
                .map_or(merged.len(), |i| r.end + i + 1);
            spans.push((start, end, Some(imp.added_by)));
        }
    }
    spans.sort_by_key(|&(s, e, _)| (s, e));
    let mut blocks: Vec<(usize, usize, Option<MergeSide>)> = Vec::new();
    for (s, e, side) in spans {
        match blocks.last_mut() {
            Some(last) if s <= last.1 => {
                last.1 = last.1.max(e);
                if last.2 != side {
                    last.2 = None;
                }
            }
            _ => blocks.push((s, e, side)),
        }
    }
    let mut out = String::with_capacity(merged.len() + blocks.len() * 4 * (size + 8));
    let mut pos = 0;
    for &(s, e, side) in &blocks {
        out.push_str(&merged[pos..s]);
        pos = e;
        let lines = &merged[s..e];
        let eol = if lines.ends_with("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let section = |out: &mut String, keep: bool| {
            if keep {
                out.push_str(lines);
                if !lines.ends_with('\n') {
                    out.push_str(eol);
                }
            }
        };
        let marker = |out: &mut String, c: char, label: &str| {
            for _ in 0..size {
                out.push(c);
            }
            if !label.is_empty() {
                out.push(' ');
                out.push_str(label);
            }
            out.push_str(eol);
        };
        marker(&mut out, '<', "ours");
        section(&mut out, side != Some(MergeSide::Theirs));
        if style != ConflictStyle::Merge {
            marker(&mut out, '|', "base");
        }
        marker(&mut out, '=', "");
        section(&mut out, side != Some(MergeSide::Ours));
        marker(&mut out, '>', "theirs");
    }
    out.push_str(&merged[pos..]);
    (out, blocks.len())
}

/// Imports per package, per version; `None` when a version has no tree or
/// the merged one has a syntax error.
type Counts<'a> = [HashMap<(&'a str, bool), usize>; 4];
fn import_counts<'a>(f: &FileAnalysis<'a>) -> Option<Counts<'a>> {
    let mut counts: Counts = Default::default();
    for (v, c) in counts.iter_mut().enumerate() {
        let tree = f.tree(v)?;
        if v == MERGED && tree.root_node().has_error() {
            return None;
        }
        let src = f.src[v];
        super::walk(&tree, |node| {
            if let Some(pkg) = specifier(node, src, f.lang) {
                *c.entry(pkg).or_insert(0) += 1;
            }
        });
    }
    Some(counts)
}

/// The imported package and whether it uses statement-level `import type` or `export type`.
fn specifier<'a>(node: Node, src: &'a str, lang: Language) -> Option<(&'a str, bool)> {
    let lit = match node.kind() {
        "import_statement" | "export_statement" | "import_require_clause" => {
            node.child_by_field_name("source")?
        }
        "call_expression" => {
            let callee = node.child_by_field_name("function")?;
            let is_import = crate::parse::is_import(callee, src)
                || (callee.kind() == "identifier"
                    && src.get(callee.byte_range()) == Some("require"));
            if !is_import {
                return None;
            }
            let args = node.child_by_field_name("arguments")?;
            let mut cursor = args.walk();
            // A comment (`/* webpackChunkName: "x" */`) is a named child too.
            let first = args.named_children(&mut cursor).find(|n| !n.is_extra())?;
            first
        }
        _ => return None,
    };
    if lit.kind() != "string" {
        return None;
    }
    let text = src.get(lit.byte_range())?;
    let pkg = package_name(text.trim_matches(['"', '\'']))?;
    let type_only = matches!(lang, Language::TypeScript | Language::Tsx) && explicit_type(node);
    Some((pkg, type_only))
}

/// Only statement-level type imports and exports are always erased.
/// Inline `{ type T }` can still load the module under `verbatimModuleSyntax`.
fn explicit_type(node: Node) -> bool {
    let has_type = |n: Node| {
        let mut cursor = n.walk();
        let result = n.children(&mut cursor).any(|c| c.kind() == "type");
        result
    };
    match node.kind() {
        "import_statement" | "export_statement" => has_type(node),
        // `import type x = require('p')`: `type` belongs to the statement.
        "import_require_clause" => node.parent().is_some_and(has_type),
        _ => false,
    }
}

/// The npm package a bare specifier names: `lodash/fp` -> `lodash`,
/// `@scope/pkg/sub` -> `@scope/pkg`; `None` for relative, absolute,
/// `#internal` and `scheme:` specifiers.
fn package_name(spec: &str) -> Option<&str> {
    if spec.is_empty() || spec.starts_with(['.', '/', '#']) {
        return None;
    }
    let end = if spec.starts_with('@') {
        let slash = spec.find('/')?;
        if slash == 1 {
            return None;
        }
        spec[slash + 1..]
            .find('/')
            .map_or(spec.len(), |i| slash + 1 + i)
    } else {
        spec.find('/').unwrap_or(spec.len())
    };
    let name = &spec[..end];
    let ok = !name.ends_with('/')
        && !name.contains(':')
        && !name.contains(char::is_whitespace)
        && !name.contains('\\');
    ok.then_some(name)
}

/// The packages a `package.json` text declares; empty for an absent file,
/// `None` when it does not parse.
fn declared(text: &str) -> Option<Manifest> {
    if text.len() > super::MAX_FILE_BYTES {
        return None;
    }
    if text.trim().is_empty() {
        return Some(Manifest::default());
    }
    let json: serde_json::Value = serde_json::from_str(text).ok()?;
    let mut out = BTreeSet::new();
    for section in SECTIONS {
        if let Some(deps) = json.get(section).and_then(|d| d.as_object()) {
            out.extend(deps.keys().cloned());
        }
    }
    let name = json
        .get("name")
        .and_then(|n| n.as_str())
        .filter(|n| package_name(n) == Some(*n))
        .map(str::to_owned);
    let mut workspace = Workspace::default();
    if let Some(patterns) = json
        .get("workspaces")
        .and_then(|w| w.get("packages").unwrap_or(w).as_array())
    {
        for pattern in patterns.iter().filter_map(|p| p.as_str()) {
            let (include, p) = pattern
                .strip_prefix('!')
                .map_or((true, pattern), |p| (false, p));
            let p = p.trim_end_matches('/');
            if p.starts_with('/')
                || p.contains(['[', ']', '{', '}', '\\', '!', '(', ')'])
                || p.split('/').any(|s| s == "..")
            {
                if !include {
                    workspace.0.clear();
                    break;
                }
                continue;
            }
            match crate::policy::Glob::path(p) {
                Ok(glob) => workspace.0.push((include, glob)),
                Err(_) if !include => {
                    workspace.0.clear();
                    break;
                }
                Err(_) => {}
            }
        }
    }
    if !workspace.0.iter().any(|(include, _)| *include) {
        workspace.0.clear();
    }
    Some(Manifest {
        deps: out,
        name,
        workspace,
    })
}

/// The directory of a `package.json` path (`""` at the root).
fn manifest_dir(path: &str) -> Option<&str> {
    if path == MANIFEST {
        return Some("");
    }
    path.strip_suffix(MANIFEST)?.strip_suffix('/')
}

fn manifest_path(dir: &str) -> String {
    if dir.is_empty() {
        MANIFEST.to_string()
    } else {
        format!("{dir}/{MANIFEST}")
    }
}

/// Every directory above `path`, nearest first, ending with `""`.
fn ancestors(path: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut p = path;
    while let Some(i) = p.rfind('/') {
        p = &p[..i];
        out.push(p);
    }
    out.push("");
    out
}

fn is_script(path: &str) -> bool {
    matches!(
        Language::from_path(std::path::Path::new(path)),
        Some(Language::TypeScript | Language::Tsx | Language::JavaScript)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::{check_merge, check_merge_in, RepoFiles};

    #[test]
    fn package_names_of_specifiers() {
        let cases: &[(&str, Option<&str>)] = &[
            ("lodash", Some("lodash")),
            ("lodash/fp", Some("lodash")),
            ("@nestjs/common", Some("@nestjs/common")),
            ("@nestjs/common/decorators", Some("@nestjs/common")),
            ("./local", None),
            ("../up", None),
            ("/abs", None),
            ("#internal", None),
            ("node:fs", None),
            ("@scope", None),
            ("@/alias", None),
            ("", None),
        ];
        for (spec, want) in cases {
            assert_eq!(package_name(spec), *want, "{spec}");
        }
    }

    #[test]
    fn ancestors_nearest_first() {
        assert_eq!(ancestors("a/b/c.ts"), vec!["a/b", "a", ""]);
        assert_eq!(ancestors("c.ts"), vec![""]);
        assert_eq!(manifest_dir("package.json"), Some(""));
        assert_eq!(manifest_dir("pkg/a/package.json"), Some("pkg/a"));
        assert_eq!(manifest_dir("xpackage.json"), None);
    }

    /// The parser has another node for this `import` than for others.
    #[test]
    fn import_type_as_a_type_argument() {
        let import = "const a = load<typeof import('lodash')>();\n";
        let files = [
            FileVersions {
                path: "package.json",
                base: "{}",
                ours: "{}",
                theirs: r#"{"dependencies":{"lodash":"1"}}"#,
                merged: "{}",
            },
            FileVersions {
                path: "y.ts",
                base: "",
                ours: "",
                theirs: import,
                merged: import,
            },
        ];
        let found = check_merge(&files);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].symbol, "lodash");
    }

    /// Shrunk from `tests/property_npm_deps.rs`: a comment before the
    /// specifier hid the import.
    #[test]
    fn comment_before_the_specifier() {
        for import in [
            "const b0 = require(/* c */ 'lodash');\n",
            "const b0 = import(/* webpackChunkName: \"x\" */ 'lodash');\n",
            "const b0 = import(\n  // why\n  'lodash'\n);\n",
        ] {
            for path in ["y.ts", "y.tsx", "y.js"] {
                let files = [
                    FileVersions {
                        path: "package.json",
                        base: "{}",
                        ours: "{}",
                        theirs: r#"{"dependencies":{"lodash":"1"}}"#,
                        merged: "{}",
                    },
                    FileVersions {
                        path,
                        base: "",
                        ours: "",
                        theirs: import,
                        merged: import,
                    },
                ];
                let found = check_merge(&files);
                assert_eq!(found.len(), 1, "{path} {import}: {found:?}");
                assert_eq!(found[0].symbol, "lodash");
            }
        }
    }

    /// Shrunk from `tests/property_npm_deps.rs`: `import type x = require()`
    /// counted as a runtime import, which `@types/p` does not satisfy.
    #[test]
    fn import_type_require_is_type_only() {
        let types = r#"{"devDependencies":{"@types/rxjs":"1"}}"#;
        let both = r#"{"dependencies":{"rxjs":"1"},"devDependencies":{"@types/rxjs":"1"}}"#;
        let type_only = "import type b0 = require('rxjs');\n";
        let runtime = "import b0 = require('rxjs');\n";
        for (import, ours, merged, want) in [
            // Only the types were declared, and the merge dropped them.
            (type_only, types, "{}", 1),
            // The types are left: enough for a type import only.
            (type_only, both, types, 0),
            (runtime, both, types, 1),
            (runtime, types, "{}", 0),
        ] {
            let files = [
                FileVersions {
                    path: "package.json",
                    base: "{}",
                    ours,
                    theirs: "{}",
                    merged,
                },
                FileVersions {
                    path: "y.ts",
                    base: "",
                    ours: import,
                    theirs: "",
                    merged: import,
                },
            ];
            let found = check_merge(&files);
            assert_eq!(found.len(), want, "{import} {ours} {merged}: {found:?}");
        }
    }

    const PKG_BASE: &str = r#"{"name":"x","dependencies":{"lodash":"^4","rxjs":"^7"}}"#;
    /// Theirs replaced lodash with es-toolkit (nestjs/swagger v12).
    const PKG_NO_LODASH: &str = r#"{"name":"x","dependencies":{"es-toolkit":"^1","rxjs":"^7"}}"#;
    const SRC_BASE: &str = "import { a } from './a';\n\nexport const f = () => a;\n";
    const SRC_LODASH: &str =
        "import { cloneDeep } from 'lodash';\nimport { a } from './a';\n\nexport const f = () => cloneDeep(a);\n";

    /// One merge: a TypeScript file and a `package.json`, each as
    /// `[base, ours, theirs, merged]`.
    struct Case {
        name: &'static str,
        src_path: &'static str,
        src: [&'static str; 4],
        pkg_path: &'static str,
        pkg: [&'static str; 4],
        /// The side blamed, `None` inside for a finding with no side;
        /// outer `None`: no finding.
        expect: Option<Option<MergeSide>>,
    }

    fn findings(c: &Case, repo: Option<&dyn RepoFiles>) -> Vec<Finding> {
        let files = [
            FileVersions {
                path: c.src_path,
                base: c.src[0],
                ours: c.src[1],
                theirs: c.src[2],
                merged: c.src[3],
            },
            FileVersions {
                path: c.pkg_path,
                base: c.pkg[0],
                ours: c.pkg[1],
                theirs: c.pkg[2],
                merged: c.pkg[3],
            },
        ];
        match repo {
            Some(r) => check_merge_in(&files, r),
            None => check_merge(&files),
        }
    }

    fn lodash(f: &[Finding]) -> Vec<&Finding> {
        f.iter().filter(|f| f.symbol == "lodash").collect()
    }

    #[test]
    fn import_of_a_package_the_other_side_removed() {
        let conflicted =
            "<<<<<<< ours\n{\"dependencies\":{\"lodash\":\"^4\"}}\n=======\n{}\n>>>>>>> theirs\n";
        let cases = [
            Case {
                name: "swagger 0b244611a479: ours adds the import, theirs drops lodash",
                src_path: "lib/services/wrapper.ts",
                src: [SRC_BASE, SRC_LODASH, SRC_BASE, SRC_LODASH],
                pkg_path: "package.json",
                pkg: [PKG_BASE, PKG_BASE, PKG_NO_LODASH, PKG_NO_LODASH],
                expect: Some(Some(MergeSide::Theirs)),
            },
            Case {
                name: "mirrored sides, require() in JavaScript, nested package",
                src_path: "packages/a/src/x.js",
                src: [
                    "const a = 1;\n",
                    "const a = 1;\n",
                    "const fp = require('lodash/fp');\nconst a = 1;\n",
                    "const fp = require('lodash/fp');\nconst a = 1;\n",
                ],
                pkg_path: "packages/a/package.json",
                pkg: [PKG_BASE, PKG_NO_LODASH, PKG_BASE, PKG_NO_LODASH],
                expect: Some(Some(MergeSide::Ours)),
            },
            Case {
                name: "resolution dropped a package ours added with its import",
                src_path: "src/x.ts",
                src: [SRC_BASE, SRC_LODASH, SRC_BASE, SRC_LODASH],
                pkg_path: "package.json",
                pkg: [PKG_NO_LODASH, PKG_BASE, PKG_NO_LODASH, PKG_NO_LODASH],
                expect: Some(None),
            },
            Case {
                name: "the resolution kept lodash",
                src_path: "src/x.ts",
                src: [SRC_BASE, SRC_LODASH, SRC_BASE, SRC_LODASH],
                pkg_path: "package.json",
                pkg: [PKG_BASE, PKG_BASE, PKG_NO_LODASH, PKG_BASE],
                expect: None,
            },
            Case {
                name: "the resolution switched the import (the human's fix)",
                src_path: "src/x.ts",
                src: [
                    SRC_BASE,
                    SRC_LODASH,
                    SRC_BASE,
                    "import { cloneDeep } from 'es-toolkit/compat';\nimport { a } from './a';\n\nexport const f = () => cloneDeep(a);\n",
                ],
                pkg_path: "package.json",
                pkg: [PKG_BASE, PKG_BASE, PKG_NO_LODASH, PKG_NO_LODASH],
                expect: None,
            },
            Case {
                name: "the import was already in base: the removing side's own break",
                src_path: "src/x.ts",
                src: [SRC_LODASH, SRC_LODASH, SRC_LODASH, SRC_LODASH],
                pkg_path: "package.json",
                pkg: [PKG_BASE, PKG_BASE, PKG_NO_LODASH, PKG_NO_LODASH],
                expect: None,
            },
            Case {
                name: "both sides add the import",
                src_path: "src/x.ts",
                src: [SRC_BASE, SRC_LODASH, SRC_LODASH, SRC_LODASH],
                pkg_path: "package.json",
                pkg: [PKG_BASE, PKG_BASE, PKG_NO_LODASH, PKG_NO_LODASH],
                expect: None,
            },
            Case {
                name: "package.json in a sibling directory does not govern the file",
                src_path: "packages/b/x.ts",
                src: [SRC_BASE, SRC_LODASH, SRC_BASE, SRC_LODASH],
                pkg_path: "packages/a/package.json",
                pkg: [PKG_BASE, PKG_BASE, PKG_NO_LODASH, PKG_NO_LODASH],
                expect: None,
            },
            Case {
                name: "merged package.json still conflicted: unknown",
                src_path: "src/x.ts",
                src: [SRC_BASE, SRC_LODASH, SRC_BASE, SRC_LODASH],
                pkg_path: "package.json",
                pkg: [PKG_BASE, PKG_BASE, PKG_NO_LODASH, conflicted],
                expect: None,
            },
            Case {
                name: "moved to devDependencies still declares it",
                src_path: "src/x.ts",
                src: [SRC_BASE, SRC_LODASH, SRC_BASE, SRC_LODASH],
                pkg_path: "package.json",
                pkg: [
                    PKG_BASE,
                    PKG_BASE,
                    r#"{"dependencies":{"rxjs":"^7"},"devDependencies":{"lodash":"^4"}}"#,
                    r#"{"dependencies":{"rxjs":"^7"},"devDependencies":{"lodash":"^4"}}"#,
                ],
                expect: None,
            },
            Case {
                name: "merged source has a syntax error",
                src_path: "src/x.ts",
                src: [SRC_BASE, SRC_LODASH, SRC_BASE, "import { cloneDeep } from 'lodash';\n<<<<<<< ours\n"],
                pkg_path: "package.json",
                pkg: [PKG_BASE, PKG_BASE, PKG_NO_LODASH, PKG_NO_LODASH],
                expect: None,
            },
            Case {
                name: "not a JavaScript or TypeScript file",
                src_path: "src/x.py",
                src: ["a = 1\n", "import lodash\na = 1\n", "a = 1\n", "import lodash\na = 1\n"],
                pkg_path: "package.json",
                pkg: [PKG_BASE, PKG_BASE, PKG_NO_LODASH, PKG_NO_LODASH],
                expect: None,
            },
        ];
        for c in &cases {
            let found = findings(c, None);
            let got = lodash(&found);
            match c.expect {
                None => assert!(got.is_empty(), "{}: expected none, got {got:#?}", c.name),
                Some(side) => {
                    assert_eq!(got.len(), 1, "{}: {found:#?}", c.name);
                    let f = got[0];
                    assert_eq!(f.kind, FindingKind::BrokenReference, "{}", c.name);
                    assert_eq!(f.side, side, "{}", c.name);
                    assert_eq!(f.path.as_deref(), Some(c.src_path), "{}", c.name);
                }
            }
        }
    }

    #[test]
    fn swagger_message_names_the_package_and_sides() {
        let c = Case {
            name: "swagger",
            src_path: "lib/x.ts",
            src: [SRC_BASE, SRC_LODASH, SRC_BASE, SRC_LODASH],
            pkg_path: "package.json",
            pkg: [PKG_BASE, PKG_BASE, PKG_NO_LODASH, PKG_NO_LODASH],
            expect: None,
        };
        let found = findings(&c, None);
        assert_eq!(
            found.iter().map(|f| f.to_string()).collect::<Vec<_>>(),
            vec![
                "lib/x.ts: broken-reference: theirs removed `lodash` from package.json, but ours \
                 added an import of it that the merge kept"
            ]
        );
    }

    /// A repository whose unchanged files are given by path.
    struct Repo(&'static [(&'static str, &'static str)]);
    impl RepoFiles for Repo {
        fn read(&self, paths: &[String]) -> Vec<Option<String>> {
            paths
                .iter()
                .map(|p| {
                    self.0
                        .iter()
                        .find(|(q, _)| q == p)
                        .map(|(_, t)| t.to_string())
                })
                .collect()
        }
    }

    #[test]
    fn an_unchanged_workspace_root_that_still_declares_it_clears_the_finding() {
        let c = Case {
            name: "workspace",
            src_path: "packages/a/src/x.ts",
            src: [SRC_BASE, SRC_LODASH, SRC_BASE, SRC_LODASH],
            pkg_path: "packages/a/package.json",
            pkg: [PKG_BASE, PKG_BASE, PKG_NO_LODASH, PKG_NO_LODASH],
            expect: None,
        };
        // Without the repository it is reported; with a root package.json
        // that declares lodash it is not; with one that doesn't, it is.
        assert_eq!(lodash(&findings(&c, None)).len(), 1);
        let root = Repo(&[("package.json", r#"{"devDependencies":{"lodash":"^4"}}"#)]);
        assert!(lodash(&findings(&c, Some(&root))).is_empty());
        let other = Repo(&[("package.json", r#"{"devDependencies":{"jest":"^29"}}"#)]);
        assert_eq!(lodash(&findings(&c, Some(&other))).len(), 1);
        let broken = Repo(&[("packages/package.json", "{ not json")]);
        assert!(lodash(&findings(&c, Some(&broken))).is_empty());
    }

    #[test]
    fn no_package_json_change_reads_nothing() {
        let files = [FileVersions {
            path: "src/x.ts",
            base: SRC_BASE,
            ours: SRC_LODASH,
            theirs: SRC_BASE,
            merged: SRC_LODASH,
        }];
        assert!(Manifests::of(&files).is_none());
        let pkg = [FileVersions {
            path: "package.json",
            base: PKG_BASE,
            ours: PKG_BASE,
            theirs: r#"{"dependencies":{"lodash":"^4","rxjs":"^8"}}"#,
            merged: r#"{"dependencies":{"lodash":"^4","rxjs":"^8"}}"#,
        }];
        assert!(Manifests::of(&pkg).is_none());
    }

    #[test]
    fn import_forms_each_count() {
        let forms = [
            "import x from 'lodash';\n",
            "import * as x from \"lodash\";\n",
            "import 'lodash';\n",
            "export { x } from 'lodash';\n",
            "const x = require('lodash');\n",
            "const x = await import('lodash');\n",
            "import x = require('lodash');\n",
        ];
        for form in forms {
            let c = Case {
                name: form,
                src_path: "x.ts",
                src: ["const a = 1;\n", form, "const a = 1;\n", form],
                pkg_path: "package.json",
                pkg: [PKG_BASE, PKG_BASE, PKG_NO_LODASH, PKG_NO_LODASH],
                expect: None,
            };
            assert_eq!(lodash(&findings(&c, None)).len(), 1, "{form}");
        }
    }

    /// The merge driver's view (bead yonk-jmjg): one script, and every
    /// `package.json` above it in each version.
    fn driver(
        src_path: &str,
        src: [&str; 4],
        manifests: &[(&str, [&str; 4])],
    ) -> Option<Vec<MissingImport>> {
        let script = FileVersions {
            path: src_path,
            base: src[0],
            ours: src[1],
            theirs: src[2],
            merged: src[3],
        };
        let files: Vec<FileVersions> = manifests
            .iter()
            .map(|(path, v)| FileVersions {
                path,
                base: v[0],
                ours: v[1],
                theirs: v[2],
                merged: v[3],
            })
            .collect();
        script_missing_imports(&script, &files)
    }

    #[test]
    fn workspace_providers_follow_each_revision() {
        let root = "repo/package.json";
        let member = "repo/libs/core/package.json";
        let pkg = r#"{"name":"@org/util"}"#;
        let dep = r#"{"dependencies":{"@org/util":"1"}}"#;
        let import = "import x from '@org/util/sub';";
        let script = ["", import, "", import];
        let run = |roots, path, members| {
            driver(
                "repo/app/main.ts",
                script,
                &[(root, roots), (path, members)],
            )
            .unwrap()
        };
        for ws in [
            r#"{"workspaces":["./libs/core/"]}"#,
            r#"{"workspaces":{"packages":["libs/*"]}}"#,
        ] {
            assert!(run([dep, dep, ws, ws], member, [pkg; 4]).is_empty());
            for replacement in ["", r#"{"name":"new"}"#, "{}"] {
                let found = run([ws; 4], member, [pkg, pkg, replacement, replacement]);
                assert_eq!(found.len(), 1);
                assert_eq!(found[0].finding.side, Some(MergeSide::Theirs));
                assert_eq!(found[0].finding.symbol, "@org/util");
            }
            let excluded = r#"{"workspaces":["libs/*","!libs/core"]}"#;
            assert_eq!(run([ws, ws, excluded, excluded], member, [pkg; 4]).len(), 1);
            assert_eq!(
                run([dep, dep, ws, ws], "libs/core/package.json", [pkg; 4]).len(),
                1
            );
            assert_eq!(run([dep, dep, ws, ws], member, [dep; 4]).len(), 1);
        }
        for ws in [r#"{"workspaces":["**"]}"#, r#"{"workspaces":["***"]}"#] {
            assert_eq!(
                run(
                    [dep, dep, ws, ws],
                    "repo/node_modules/core/package.json",
                    [pkg; 4]
                )
                .len(),
                1
            );
        }
    }

    #[test]
    fn type_only_imports_use_the_last_available_provider() {
        let dep = r#"{"dependencies":{"@org/pkg":"1"}}"#;
        let types = r#"{"devDependencies":{"@types/org__pkg":"1"}}"#;
        for import in [
            "import type { T } from '@org/pkg/sub';",
            "export type {T} from '@org/pkg';",
        ] {
            for path in ["x.ts", "x.tsx"] {
                let run = |src, versions| driver(path, src, &[("package.json", versions)]).unwrap();
                assert!(run(["", import, "", import], [dep, dep, types, types]).is_empty());
                assert!(run([import; 4], [types, types, "", ""]).is_empty());
                let found = run(["", "", import, import], [types, "", types, ""]);
                assert_eq!(found.len(), 1, "{import}");
                assert_eq!(found[0].finding.kind, FindingKind::BrokenReference);
                assert_eq!(found[0].finding.side, Some(MergeSide::Ours));
                assert_eq!(found[0].finding.symbol, "@org/pkg");
                assert!(found[0].finding.message.contains("@types/org__pkg"));
                assert_eq!(found[0].ranges, vec![0..import.len()]);
            }
        }
    }

    #[test]
    fn inline_type_imports_are_runtime_imports() {
        let dep = r#"{"dependencies":{"@org/pkg":"1"}}"#;
        let types = r#"{"devDependencies":{"@types/org__pkg":"1"}}"#;
        for import in [
            "import { type T } from '@org/pkg';",
            "export { type T } from '@org/pkg';",
        ] {
            for path in ["x.ts", "x.tsx"] {
                let run = |src, versions| driver(path, src, &[("package.json", versions)]).unwrap();
                let found = run(["", import, "", import], [dep, dep, types, types]);
                assert_eq!(found.len(), 1, "{path}: {import}");
                assert_eq!(found[0].finding.symbol, "@org/pkg");
                assert_eq!(found[0].finding.side, Some(MergeSide::Theirs));
                assert!(!found[0].finding.message.contains("@types/org__pkg"));
                assert_eq!(found[0].ranges, vec![0..import.len()]);
                assert!(run([import; 4], [types, types, "", ""]).is_empty());
            }
        }
    }

    #[test]
    fn types_do_not_supply_runtime_imports() {
        let types = r#"{"devDependencies":{"@types/lodash":"1"}}"#;
        let manifests = [("package.json", [PKG_BASE, PKG_BASE, types, types])];
        for runtime in [
            "import { type T } from 'lodash';",
            "export { type T } from 'lodash';",
            "import {} from 'lodash';",
            "import {type T, x} from 'lodash';",
            "import x from 'lodash';",
            "require('lodash')",
            "import('lodash')",
        ] {
            let src = format!("{runtime}\nimport type {{ T2 }} from 'lodash';");
            let found = driver("x.ts", ["", &src, "", &src], &manifests).unwrap();
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].ranges, vec![0..runtime.len()]);
        }
        let js = "import x from 'lodash';";
        assert_eq!(
            driver("x.js", ["", js, "", js], &manifests).unwrap().len(),
            1
        );
    }

    #[test]
    fn driver_finds_the_added_import_and_where_it_is() {
        let src = [SRC_BASE, SRC_LODASH, SRC_BASE, SRC_LODASH];
        let pkg = [PKG_BASE, PKG_BASE, PKG_NO_LODASH, PKG_NO_LODASH];
        let found = driver("lib/x.ts", src, &[("package.json", pkg)]).unwrap();
        assert_eq!(found.len(), 1, "{found:#?}");
        assert_eq!(found[0].finding.symbol, "lodash");
        assert_eq!(found[0].added_by, MergeSide::Ours);
        assert_eq!(found[0].finding.side, Some(MergeSide::Theirs));
        let r = found[0].ranges.clone();
        assert_eq!(r.len(), 1);
        assert_eq!(
            &SRC_LODASH[r[0].clone()],
            "import { cloneDeep } from 'lodash';"
        );
        // Mirrored: theirs adds the import, ours drops lodash.
        let src = [SRC_BASE, SRC_BASE, SRC_LODASH, SRC_LODASH];
        let pkg = [PKG_BASE, PKG_NO_LODASH, PKG_BASE, PKG_NO_LODASH];
        let found = driver("lib/x.ts", src, &[("package.json", pkg)]).unwrap();
        assert_eq!(found.len(), 1, "{found:#?}");
        assert_eq!(found[0].added_by, MergeSide::Theirs);
    }

    #[test]
    fn driver_keeps_an_unchanged_workspace_root_that_declares_it_clean() {
        let src = [SRC_BASE, SRC_LODASH, SRC_BASE, SRC_LODASH];
        let pkg = [PKG_BASE, PKG_BASE, PKG_NO_LODASH, PKG_NO_LODASH];
        let root = r#"{"devDependencies":{"lodash":"^4"}}"#;
        let other = r#"{"devDependencies":{"jest":"^29"}}"#;
        let path = "packages/a/src/x.ts";
        let with_root = |root: &'static str| {
            driver(
                path,
                src,
                &[
                    ("packages/a/package.json", pkg),
                    ("package.json", [root; 4]),
                ],
            )
            .unwrap()
        };
        assert!(with_root(root).is_empty());
        assert_eq!(with_root(other).len(), 1);
        // An unchanged root that does not parse: unknown, never reported.
        assert!(with_root("{ not json").is_empty());
    }

    #[test]
    fn driver_reads_no_script_when_no_manifest_lost_a_package() {
        // A script too large to analyze: unknown only when it matters.
        let big = format!("{SRC_LODASH}{}", "// pad\n".repeat(200_000));
        let src = [SRC_BASE, big.as_str(), SRC_BASE, big.as_str()];
        let kept = [PKG_BASE, PKG_BASE, PKG_BASE, PKG_BASE];
        assert_eq!(
            driver("x.ts", src, &[("package.json", kept)]),
            Some(Vec::new())
        );
        assert_eq!(driver("x.ts", src, &[]), Some(Vec::new()));
        let dropped = [PKG_BASE, PKG_BASE, PKG_NO_LODASH, PKG_NO_LODASH];
        assert_eq!(driver("x.ts", src, &[("package.json", dropped)]), None);
    }

    #[test]
    fn may_add_package_import_scans_added_lines() {
        let split = "import {\n  cloneDeep,\n} from\n  'lodash';\n";
        let duplicate_single = format!("{SRC_LODASH}{SRC_LODASH}");
        let duplicate_split = format!("{split}{split}");
        let regex_base = "const trim = (s) => s.replace(/\\/*$/, '');\nexport function f() {}\n";
        let regex_ours = format!("{regex_base}const _ = require('lodash');\n");
        let tpl_base = "const t = `\n/*\n`;\nexport function f() {}\n";
        let tpl_ours = format!("{tpl_base}const m = import('lodash');\n");
        let simple_split = "import x from\n  'lodash';\n";
        let regex_split = format!("{regex_base}{simple_split}");
        let tpl_split = format!("{tpl_base}{simple_split}");
        let regex_call = format!("{regex_base}const x = require\n  (\n  'lodash');\n");
        let cases: &[(&str, &str, &str, &str, bool)] = &[
            ("x.js", regex_base, regex_split.as_str(), regex_base, true),
            ("x.js", tpl_base, tpl_split.as_str(), tpl_base, true),
            ("x.js", regex_base, regex_call.as_str(), regex_base, true),
            ("x.js", "", "import { \"a-b\" as ab } from\n  'lodash';\n", "", true),
            ("x.js", regex_split.as_str(), regex_split.as_str(), regex_split.as_str(), false),
            ("x.js", regex_base, regex_ours.as_str(), regex_base, true),
            ("x.js", tpl_base, tpl_ours.as_str(), tpl_base, true),
            ("x.ts", SRC_BASE, SRC_LODASH, SRC_BASE, true),
            ("x.ts", SRC_BASE, SRC_BASE, SRC_LODASH, true),
            ("x.js", "", "const _ = require(\"lodash\");\n", "", true),
            ("x.ts", SRC_LODASH, SRC_LODASH, SRC_LODASH, false),
            ("x.ts", SRC_BASE, "const a = 'b';\n", SRC_BASE, false),
            ("x.ts", SRC_BASE, SRC_BASE, SRC_BASE, false),
            ("x.ts", "", "", "", false),
            // A second copy of a line base already has.
            (
                "x.ts",
                SRC_LODASH,
                duplicate_single.as_str(),
                SRC_LODASH,
                true,
            ),
            ("x.py", "", "from lodash import x  # 'q'\n", "", false),
            // Split static imports, on either side.
            ("x.ts", SRC_BASE, split, SRC_BASE, true),
            ("x.ts", SRC_BASE, SRC_BASE, split, true),
            (
                "x.ts",
                "",
                "export {\n  x,\n} from\n  \"lodash\";\n",
                "",
                true,
            ),
            ("x.ts", "", "import\n  'lodash';\n", "", true),
            (
                "x.js",
                "",
                "const _ = require(\n  'lodash'\n);\n",
                "",
                true,
            ),
            (
                "x.js",
                "",
                "const _ = import(\n  'lodash'\n);\n",
                "",
                true,
            ),
            (
                "x.ts",
                "",
                "import _ = require(\n  'lodash'\n);\n",
                "",
                true,
            ),
            // The opening parenthesis can be on its own line too.
            (
                "x.js",
                "",
                "const _ = require\n(\n  'lodash'\n);\n",
                "",
                true,
            ),
            (
                "x.js",
                "",
                "const _ = import\n(\n  'lodash'\n);\n",
                "",
                true,
            ),
            (
                "x.ts",
                "",
                "import x from\n// where it comes from\n\n/* still the same import */\n  'lodash';\n",
                "",
                true,
            ),
            // Changing only the specifier is still adding an import candidate.
            (
                "x.ts",
                "import x from\n  'old-package';\n",
                "import x from\n  'lodash';\n",
                "import x from\n  'old-package';\n",
                true,
            ),
            // The introducing line is part of a split candidate's identity.
            (
                "x.ts",
                "import oldName from\n  'lodash';\n",
                "import newName from\n  'lodash';\n",
                "import oldName from\n  'lodash';\n",
                true,
            ),
            // A second identical split import must not be hidden by base's copy.
            ("x.ts", split, duplicate_split.as_str(), split, true),
            // Base's identical quoted line was not an import.
            (
                "x.ts",
                "const label =\n  'lodash';\n",
                "import x from\n  'lodash';\n",
                "const label =\n  'lodash';\n",
                true,
            ),
            // CRLF, no final newline, and Unicode need no special handling.
            ("x.ts", "", "import x from\r\n  '📦'", "", true),
            ("x.ts", split, split, split, false),
            (
                "x.ts",
                "",
                "const label =\n  'lodash';\n",
                "",
                false,
            ),
            ("x.ts", "", "const label =\n  '📦';", "", false),
            ("x.ts", "", "import\n// no specifier", "", false),
            ("x.js", "", "require(\n/* no specifier */", "", false),
            ("x.py", "", split, "", false),
        ];
        for (path, b, o, t, want) in cases {
            assert_eq!(
                may_add_package_import(path, b, o, t),
                *want,
                "{path} {o:?} {t:?}"
            );
        }
    }

    #[test]
    fn manifest_paths_nearest_first() {
        assert_eq!(
            manifest_paths("packages/a/src/x.ts"),
            vec![
                "packages/a/src/package.json",
                "packages/a/package.json",
                "packages/package.json",
                "package.json"
            ]
        );
    }

    fn missing(ranges: &[(usize, usize)], added_by: MergeSide) -> MissingImport {
        MissingImport {
            finding: Finding {
                path: None,
                kind: FindingKind::BrokenReference,
                symbol: "lodash".into(),
                side: None,
                message: String::new(),
            },
            added_by,
            ranges: ranges.iter().map(|&(s, e)| s..e).collect(),
        }
    }

    #[test]
    fn conflict_imports_wraps_whole_lines() {
        let text = "import a from 'lodash';\nconst x = 1;\nimport {\n  b,\n} from 'lodash/fp';\n";
        let at = |needle: &str| text.find(needle).unwrap();
        let first = (at("import a"), at(";\nconst"));
        let multi = (at("import {"), text.len() - 2);
        /// Name, import ranges, adding side, style, marker size, text, blocks.
        type Case<'a> = (
            &'a str,
            &'a [(usize, usize)],
            MergeSide,
            ConflictStyle,
            usize,
            &'a str,
            usize,
        );
        let cases: &[Case] = &[
            (
                "ours added, merge style",
                &[first],
                MergeSide::Ours,
                ConflictStyle::Merge,
                0,
                "<<<<<<< ours\nimport a from 'lodash';\n=======\n>>>>>>> theirs\nconst x = 1;\nimport {\n  b,\n} from 'lodash/fp';\n",
                1,
            ),
            (
                "theirs added, diff3, marker size 3, two blocks",
                &[first, multi],
                MergeSide::Theirs,
                ConflictStyle::Diff3,
                3,
                "<<< ours\n||| base\n===\nimport a from 'lodash';\n>>> theirs\nconst x = 1;\n<<< ours\n||| base\n===\nimport {\n  b,\n} from 'lodash/fp';\n>>> theirs\n",
                2,
            ),
            ("no range", &[], MergeSide::Ours, ConflictStyle::Merge, 0, text, 0),
            ("a range past the end is skipped", &[(0, 999)], MergeSide::Ours, ConflictStyle::Merge, 0, text, 0),
        ];
        for (name, ranges, side, style, size, want, n) in cases {
            let (got, blocks) = conflict_imports(text, &[missing(ranges, *side)], *style, *size);
            assert_eq!(got, *want, "{name}");
            assert_eq!(blocks, *n, "{name}");
        }
        // No final newline, CRLF, and overlapping ranges from both sides.
        let (got, n) = conflict_imports(
            "a;\r\nimport x from 'y'",
            &[missing(&[(4, 21)], MergeSide::Ours)],
            ConflictStyle::Merge,
            0,
        );
        assert_eq!(
            got,
            "a;\r\n<<<<<<< ours\nimport x from 'y'\n=======\n>>>>>>> theirs\n"
        );
        assert_eq!(n, 1);
        let crlf = "import x from 'y';\r\n";
        let (got, _) = conflict_imports(
            crlf,
            &[
                missing(&[(0, 18)], MergeSide::Ours),
                missing(&[(7, 18)], MergeSide::Theirs),
            ],
            ConflictStyle::Merge,
            0,
        );
        assert_eq!(got, "<<<<<<< ours\r\nimport x from 'y';\r\n=======\r\nimport x from 'y';\r\n>>>>>>> theirs\r\n");
    }
}
