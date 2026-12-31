//! A relative TypeScript or JavaScript import, re-export, `require` or
//! `import()` that one side added, of a file the other side deleted (bead
//! yonk-1lp83.47). Git merges this clean, and the path no longer resolves.
//!
//! A named import of a deleted file is usually reported already, by the name
//! that is gone; this check adds nothing to that. It is for the imports that
//! carry no such name: a default import, a side effect, a JSON file, `export *`.
//!
//! Every doubt means no finding:
//!
//! - Only plain relative paths are followed, no packages and no path aliases.
//! - The path must not lead to any other file ([`alternatives`]), in the merge
//!   or in the unchanged rest of the repository. Without a repository to ask,
//!   nothing is reported.
//! - An import that copes with a missing file (`try`, `.catch`) or whose type
//!   errors are off (`@ts-ignore`) does not count as added.
//! - The deleting side must not import the file itself any more, and must not
//!   have added a line to a `.gitignore`: the file may be generated now.
//!
//! Limits: [`FileVersions`] has the same empty text for a deleted and an
//! emptied file. The repository tells them apart when ours emptied it, but not
//! when theirs did, so that is reported as deleted. A deleted binary file has
//! no text and is not seen. A file the caller left out of the merge, such as
//! one in conflict, can't be seen to stand in for the deleted one.
//!
//! Texts are searched for a path to a deleted file before anything is parsed,
//! so a merge without one costs no parse and no read.

use super::keys_ecma::resolves_to;
use super::{
    is_prose_path, mentions, plain_string, uses_ts, walk, FileAnalysis, FileVersions, Finding,
    FindingKind, MergeSide, RepoFiles, BASE, MERGED,
};
use std::collections::{BTreeSet, HashMap, HashSet};
use tree_sitter::Node;

/// The extensions an import may leave out or spell differently.
const SCRIPT: [&str; 8] = ["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"];

/// What may follow a path that an import can lead to.
const EXTENSIONS: [&str; 19] = [
    "ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs", "d.ts", "d.mts", "d.cts", "json", "node",
    "vue", "svelte", "css", "scss", "svg", "png",
];

pub(super) fn run(
    files: &[FileVersions],
    analyses: &[FileAnalysis],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    // Without the tree, an unchanged `util/index.ts` can't be ruled out.
    let Some(repo) = repo else {
        return;
    };
    let mut broken = Vec::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let deleted = Deleted::by(files, side);
        if !deleted.files.is_empty() && !ignores_more(files, side) {
            broken.extend(added_imports(files, analyses, &deleted, side));
        }
    }
    broken.retain(|b| !is_reported(b, out));
    if broken.is_empty() {
        return;
    }
    drop_resolved(files, repo, &mut broken);
    out.extend(broken.iter().map(Broken::finding));
}

/// An import one side added of a file the other side deleted.
struct Broken<'a> {
    importer: &'a str,
    source: &'a str,
    file: &'a FileVersions<'a>,
    /// The side that deleted the file.
    side: MergeSide,
}

impl Broken<'_> {
    fn finding(&self) -> Finding {
        let (by, other) = (self.side.name(), self.side.other().name());
        let (path, source) = (self.file.path, self.source);
        Finding {
            path: Some(self.importer.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: source.to_string(),
            side: Some(self.side),
            message: format!(
                "{by} deleted `{path}`, but {other} added an import of it (`{source}`) that the \
                 merge kept"
            ),
        }
    }
}

fn version<'a>(f: &FileVersions<'a>, v: usize) -> &'a str {
    match v {
        BASE => f.base,
        MERGED => f.merged,
        v if v == MergeSide::Ours.version() => f.ours,
        _ => f.theirs,
    }
}

/// The files one side deleted.
struct Deleted<'a> {
    files: Vec<&'a FileVersions<'a>>,
    /// The files by the [`word`] an import of them ends in, so that each
    /// import is only compared with a few.
    by_word: HashMap<&'a str, Vec<usize>>,
}

impl<'a> Deleted<'a> {
    fn by(files: &'a [FileVersions<'a>], side: MergeSide) -> Self {
        let (x, y) = (side.version(), side.other().version());
        let gone = |f: &&FileVersions| {
            f.merged.is_empty()
                && !f.base.is_empty()
                && version(f, x).is_empty()
                && !version(f, y).is_empty()
                // A git path with a space can't be looked up in the repository.
                && !f.path.contains(char::is_whitespace)
                // Types only: the code may be in another file.
                && !f.path.contains(".d.")
        };
        let files: Vec<_> = files.iter().filter(gone).collect();
        let mut by_word: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, f) in files.iter().enumerate() {
            let mut parts = f.path.rsplit('/');
            let name = parts.next().map_or("", word);
            by_word.entry(name).or_default().push(i);
            if let ("index", Some(directory)) = (name, parts.next()) {
                by_word.entry(word(directory)).or_default().push(i);
            }
        }
        Deleted { files, by_word }
    }

    /// Every deleted file that `source`, in the file at `importer`, may name.
    fn named<'s>(&'s self, importer: &'s str, source: &'s str) -> impl Iterator<Item = usize> + 's {
        let last = source.trim_end_matches('/').rsplit('/').next();
        let word = match last.unwrap_or_default() {
            "." | ".." => "index",
            last => word(last),
        };
        let some = self.by_word.get(word).map_or(&[][..], Vec::as_slice);
        some.iter()
            .copied()
            .filter(move |&i| names(importer, source, self.files[i].path))
    }

    /// The deleted file that `source` led to: a file goes before a directory.
    fn target(&self, importer: &str, source: &str) -> Option<usize> {
        self.named(importer, source).min_by_key(|&i| {
            let path = self.files[i].path;
            let own =
                target(importer, source).is_some_and(|t| script_stem(&t) == script_stem(path));
            let order = extension(path).and_then(|e| SCRIPT.iter().position(|s| *s == e));
            (!own, order)
        })
    }

    /// The deleted files that a quoted text in `src` may name, without parsing.
    fn quoted_in(&self, importer: &str, src: &str) -> HashSet<usize> {
        if self.files.is_empty() {
            return HashSet::new();
        }
        src.split(['"', '\''])
            .filter(|text| text.starts_with('.') && !text.contains('\n'))
            .flat_map(|text| self.named(importer, text).collect::<Vec<_>>())
            .collect()
    }
}

/// `name` up to its first dot.
fn word(name: &str) -> &str {
    name.split('.').next().unwrap_or_default()
}

/// What follows the last dot of the last part of `path`.
fn extension(path: &str) -> Option<&str> {
    let (_, extension) = path.rsplit('/').next()?.rsplit_once('.')?;
    Some(extension)
}

/// `path` without a JavaScript or TypeScript extension.
fn script_stem(path: &str) -> &str {
    match path.rsplit_once('.') {
        Some((stem, extension)) if SCRIPT.contains(&extension) => stem,
        _ => path,
    }
}

/// Whether the relative import `source` in the file at `importer` may name the
/// file at `path`. [`resolves_to`] ignores extensions; this does not.
fn names(importer: &str, source: &str, path: &str) -> bool {
    if resolves_to(Some(importer), source, Some(path)) != Some(true) {
        return false;
    }
    let Some(actual) = extension(path).filter(|e| SCRIPT.contains(e)) else {
        return true; // `./data.json`: the whole name was compared.
    };
    match extension(source) {
        Some("js") => matches!(actual, "js" | "ts" | "tsx"),
        Some("jsx") => matches!(actual, "jsx" | "tsx"),
        Some("mjs") => matches!(actual, "mjs" | "mts"),
        Some("cjs") => matches!(actual, "cjs" | "cts"),
        Some(e) if SCRIPT.contains(&e) => actual == e,
        // No resolver adds `.mts` and the like by itself.
        _ => matches!(actual, "ts" | "tsx" | "js" | "jsx"),
    }
}

/// The path that the relative `source` in the file at `importer` spells out,
/// empty for the repository root. `None` above that.
fn target(importer: &str, source: &str) -> Option<String> {
    let mut parts: Vec<&str> = importer.split('/').collect();
    parts.pop();
    for part in source.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// Whether `side` added a pattern to a `.gitignore`.
fn ignores_more(files: &[FileVersions], side: MergeSide) -> bool {
    files
        .iter()
        .filter(|f| f.path.rsplit('/').next() == Some(".gitignore"))
        .any(|f| {
            let before: HashSet<&str> = f.base.lines().map(str::trim).collect();
            version(f, side.version())
                .lines()
                .map(str::trim)
                .any(|l| !l.is_empty() && !l.starts_with('#') && !before.contains(l))
        })
}

/// The imports the other side added of what `side` deleted, at most one for
/// each importer and file.
fn added_imports<'a>(
    files: &'a [FileVersions<'a>],
    analyses: &'a [FileAnalysis<'_>],
    deleted: &Deleted<'a>,
    side: MergeSide,
) -> Vec<Broken<'a>> {
    let mut found: Vec<(usize, &'a str, &'a str)> = Vec::new();
    for f in analyses {
        for (i, source) in added_by(f, deleted, side).unwrap_or_default() {
            if let Some(importer) = f.path {
                found.push((i, importer, source));
            }
        }
    }
    if found.is_empty() {
        return Vec::new();
    }
    let wanted: HashSet<usize> = found.iter().map(|(i, ..)| *i).collect();
    let kept = still_imported(files, analyses, deleted, &wanted, side.version());
    found
        .into_iter()
        .filter(|(i, ..)| !kept.contains(i))
        .map(|(i, importer, source)| Broken {
            importer,
            source,
            file: deleted.files[i],
            side,
        })
        .collect()
}

/// The deleted files that `f` imports in the merge because the side that kept
/// them added that, each with its path in the import. `None` if unknown.
fn added_by<'a>(
    f: &FileAnalysis<'a>,
    deleted: &Deleted,
    side: MergeSide,
) -> Option<Vec<(usize, &'a str)>> {
    let (x, y) = (side.version(), side.other().version());
    let importer = f.path?;
    if !uses_ts(f.lang)
        || f.src[y] == f.src[BASE]
        || importer.contains(char::is_whitespace)
        || !(BASE..=MERGED).all(|v| f.tree_ok(v))
        || deleted.quoted_in(importer, f.src[MERGED]).is_empty()
        || deleted.quoted_in(importer, f.src[y]).is_empty()
    {
        return None;
    }
    let mut added: Vec<(usize, &str)> = Vec::new();
    for import in read_imports(f, MERGED)?.iter().filter(|i| !i.optional) {
        if let Some(i) = deleted.target(importer, import.source) {
            if added.iter().all(|(seen, _)| *seen != i) {
                added.push((i, import.source));
            }
        }
    }
    // Compared by file: `./util` respelled as `./util.js` is not new.
    for (v, wanted) in [(y, true), (BASE, false), (x, false)] {
        if added.is_empty() {
            break;
        }
        // Without its path in the text there is nothing to parse for.
        let quoted = deleted.quoted_in(importer, f.src[v]);
        let imports = if added.iter().any(|(i, _)| quoted.contains(i)) {
            read_imports(f, v)?
        } else {
            Vec::new()
        };
        added.retain(|(i, _)| {
            let path = deleted.files[*i].path;
            let has = imports
                .iter()
                .any(|m| !(wanted && m.optional) && names(importer, m.source, path));
            has == wanted
        });
    }
    Some(added)
}

/// Which of the `wanted` deleted files the deleting side's own version `x`
/// still imports, or may: that side was broken before the merge.
fn still_imported(
    files: &[FileVersions],
    analyses: &[FileAnalysis],
    deleted: &Deleted,
    wanted: &HashSet<usize>,
    x: usize,
) -> HashSet<usize> {
    let analyzed: HashMap<&str, &FileAnalysis> = analyses
        .iter()
        .filter_map(|a| a.path.map(|p| (p, a)))
        .collect();
    let mut kept = HashSet::new();
    for f in files.iter().filter(|f| !is_prose_path(f.path)) {
        let mut quoted = deleted.quoted_in(f.path, version(f, x));
        quoted.retain(|i| wanted.contains(i) && !kept.contains(i));
        if quoted.is_empty() {
            continue;
        }
        let imports = analyzed
            .get(f.path)
            .filter(|a| uses_ts(a.lang) && a.tree_ok(x))
            .and_then(|a| read_imports(a, x));
        // A file that can't be read, such as a `.vue` one, may import it.
        kept.extend(quoted.into_iter().filter(|&i| {
            imports.as_ref().map_or(true, |imports| {
                imports
                    .iter()
                    .any(|m| names(f.path, m.source, deleted.files[i].path))
            })
        }));
    }
    kept
}

/// One import of a relative path.
struct Import<'s> {
    source: &'s str,
    /// It is no error when the file is missing.
    optional: bool,
}

/// The relative imports in version `v` of `f`, in order. `None` if that
/// version can't be read.
fn read_imports<'s>(f: &FileAnalysis<'s>, v: usize) -> Option<Vec<Import<'s>>> {
    let src = f.src[v];
    let tree = f.tree(v)?;
    let unchecked = src.contains("@ts-nocheck");
    let mut out = Vec::new();
    let mut required = Vec::new();
    let mut own_require = false;
    walk(&tree, |node| match node.kind() {
        "import_statement" | "export_statement" | "import_require_clause" => {
            let source = node.child_by_field_name("source");
            if let Some(source) = source.and_then(|s| relative(s, src)) {
                let optional = unchecked || silenced(node, src);
                out.push(Import { source, optional });
            }
        }
        "call_expression" => {
            let Some((source, is_require)) = called(node, src) else {
                return;
            };
            let optional = unchecked || silenced(node, src) || copes(node, src);
            let import = Import { source, optional };
            if is_require {
                required.push(import);
            } else {
                out.push(import);
            }
        }
        "identifier" | "shorthand_property_identifier_pattern" => {
            own_require |= src.get(node.byte_range()) == Some("require") && !is_read(node);
        }
        _ => {}
    });
    // Another `require` than Node's may not load files.
    for mut import in required {
        import.optional |= own_require;
        out.push(import);
    }
    Some(out)
}

/// The value of the string `node` if it is a relative path without escapes.
fn relative<'s>(node: Node, src: &'s str) -> Option<&'s str> {
    plain_string(node, src).filter(|s| s.starts_with('.'))
}

/// The relative path that `import("path")` or `require("path")` loads, and
/// whether it is a `require`.
fn called<'s>(call: Node, src: &'s str) -> Option<(&'s str, bool)> {
    let function = call.child_by_field_name("function")?;
    let is_require = match function.kind() {
        _ if crate::parse::is_import(function, src) => false,
        "identifier" if src.get(function.byte_range()) == Some("require") => true,
        _ => return None,
    };
    let given = arguments(call);
    if is_require && given.len() != 1 {
        return None;
    }
    Some((relative(*given.first()?, src)?, is_require))
}

fn arguments(call: Node) -> Vec<Node> {
    let Some(arguments) = call.child_by_field_name("arguments") else {
        return Vec::new();
    };
    let mut c = arguments.walk();
    arguments
        .named_children(&mut c)
        .filter(|n| !is_comment(*n))
        .collect()
}

/// Whether the name `node` is only read here, as opposed to declared, passed
/// on or written.
fn is_read(node: Node) -> bool {
    node.parent().is_some_and(|parent| {
        let is = |field: &str| {
            parent
                .child_by_field_name(field)
                .is_some_and(|n| n.id() == node.id())
        };
        match parent.kind() {
            "call_expression" => is("function"),
            "member_expression" => is("object"),
            "unary_expression" | "binary_expression" => true,
            _ => false,
        }
    })
}

/// Whether the code around the `call` handles that it fails: a `try`, or a
/// `.catch(..)` or `.then(.., ..)` on its promise.
fn copes(call: Node, src: &str) -> bool {
    let mut node = call;
    let mut chained = true;
    while let Some(parent) = node.parent() {
        match parent.kind() {
            "try_statement" => return true,
            "member_expression" if chained => {
                let method = parent
                    .child_by_field_name("property")
                    .and_then(|p| src.get(p.byte_range()));
                let given = parent.parent().map_or(0, |call| arguments(call).len());
                if method == Some("catch") || (method == Some("then") && given > 1) {
                    return true;
                }
            }
            "call_expression" => {
                let function = parent.child_by_field_name("function");
                chained &= function.is_some_and(|f| f.id() == node.id());
            }
            "parenthesized_expression" => {}
            _ => chained = false,
        }
        node = parent;
    }
    false
}

/// Whether a comment in the statement around `node`, or right above it, turns
/// off type errors.
fn silenced(node: Node, src: &str) -> bool {
    if !src.contains("@ts-ignore") && !src.contains("@ts-expect-error") {
        return false;
    }
    let is_statement =
        |n: Node| n.kind().ends_with("_statement") || n.kind().ends_with("_declaration");
    let mut first = node;
    while let Some(parent) = first.parent() {
        if is_statement(first) && parent.kind() != "export_statement" {
            break;
        }
        first = parent;
    }
    let end = first.end_byte();
    while let Some(comment) = first.prev_sibling().filter(|n| is_comment(*n)) {
        first = comment;
    }
    src.get(first.start_byte()..end).map_or(true, |text| {
        text.contains("@ts-ignore") || text.contains("@ts-expect-error")
    })
}

fn is_comment(node: Node) -> bool {
    matches!(node.kind(), "comment" | "html_comment")
}

/// Whether another check already reported a name that the import lost.
fn is_reported(broken: &Broken, out: &[Finding]) -> bool {
    out.iter().any(|o| {
        o.kind == FindingKind::BrokenReference
            && o.path.as_deref() == Some(broken.importer)
            && o.side == Some(broken.side)
            && mentions(broken.file.base, &o.symbol)
    })
}

/// Every path that `source` in the file at `importer` may lead to, whatever
/// the resolver: more than any one of them tries.
fn alternatives(importer: &str, source: &str) -> Option<Vec<String>> {
    let target = target(importer, source)?;
    let mut out = Vec::new();
    let directory = if target.is_empty() {
        String::new() // The repository root.
    } else {
        let stem = script_stem(&target);
        for e in EXTENSIONS {
            out.push(format!("{target}.{e}"));
            out.push(format!("{stem}.{e}"));
        }
        for platform in ["ios", "android", "native", "web"] {
            for e in ["ts", "tsx", "js", "jsx"] {
                out.push(format!("{stem}.{platform}.{e}"));
            }
        }
        out.push(target.clone());
        format!("{target}/")
    };
    out.extend(EXTENSIONS.map(|e| format!("{directory}index.{e}")));
    out.push(format!("{directory}package.json"));
    Some(out)
}

/// Drop each import that still leads to a file, asking `repo` at most once.
fn drop_resolved(files: &[FileVersions], repo: &dyn RepoFiles, broken: &mut Vec<Broken>) {
    let changed: HashSet<&str> = files.iter().map(|f| f.path).collect();
    // Without text in any version it is an empty file that was added. Paths
    // are compared without case, as some file systems do.
    let present: HashSet<String> = files
        .iter()
        .filter(|f| !f.merged.is_empty() || (BASE..=MERGED).all(|v| version(f, v).is_empty()))
        .map(|f| f.path.to_ascii_lowercase())
        .collect();
    let mut wanted: BTreeSet<String> = BTreeSet::new();
    broken.retain(|b| {
        let Some(paths) = alternatives(b.importer, b.source) else {
            return false;
        };
        if paths
            .iter()
            .any(|p| present.contains(&p.to_ascii_lowercase()))
        {
            return false;
        }
        wanted.extend(paths.into_iter().filter(|p| !changed.contains(p.as_str())));
        wanted.insert(b.file.path.to_string());
        true
    });
    if broken.is_empty() {
        return;
    }
    let wanted: Vec<String> = wanted.into_iter().collect();
    let read = repo.read(&wanted);
    let found: HashMap<&str, &str> = wanted
        .iter()
        .zip(&read)
        .filter_map(|(path, text)| Some((path.as_str(), text.as_deref()?)))
        .collect();
    broken.retain(|b| {
        let emptied = found
            .get(b.file.path)
            .is_some_and(|text| text.trim().is_empty());
        let other = |p: &String| p != b.file.path && !changed.contains(p.as_str());
        !emptied
            && alternatives(b.importer, b.source).is_some_and(|paths| {
                !paths
                    .iter()
                    .any(|p| other(p) && found.contains_key(p.as_str()))
            })
    });
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, FileVersions, RepoFiles};
    use super::run;

    struct NoFiles;

    impl RepoFiles for NoFiles {
        fn read(&self, paths: &[String]) -> Vec<Option<String>> {
            vec![None; paths.len()]
        }
    }

    /// The findings of a merge in which theirs turns `util.ts` into `util` and
    /// ours adds `a.ts`, and how many parses they took.
    fn check(util: &str, importer: &str) -> (usize, usize) {
        let base = "export default function x() {}\n";
        let versions = [
            FileVersions {
                path: "util.ts",
                base,
                ours: base,
                theirs: util,
                merged: util,
            },
            FileVersions {
                path: "a.ts",
                base: "",
                ours: importer,
                theirs: "",
                merged: importer,
            },
        ];
        // Without kept trees, every tree the check asks for is a parse.
        let files: Vec<_> = versions
            .iter()
            .map(|f| analyze_file(f, false).expect("parses"))
            .collect();
        let parses = || crate::parse::CACHED_PARSES.with(|n| n.get());
        let before = parses();
        let mut out = Vec::new();
        run(&versions, &files, Some(&NoFiles), &mut out);
        (out.len(), parses() - before)
    }

    #[test]
    fn it_parses_nothing_unless_a_path_to_a_deleted_file_was_added() {
        let import = "import y from './util';\ny();\n";
        for (name, util, importer) in [
            ("only edited", "export default function z() {}\n", import),
            ("no import", "", "export const util = 1;\n"),
            ("another file", "", "import y from './utils';\ny();\n"),
            ("a package", "", "import y from 'util';\ny();\n"),
        ] {
            assert_eq!(check(util, importer), (0, 0), "{name}");
        }
        let (found, parses) = check("", import);
        assert_eq!(found, 1);
        assert!(parses > 0, "the counts above would miss a parse");
    }
}
