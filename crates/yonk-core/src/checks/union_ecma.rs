//! Part of check 5, [`FindingKind::MissingField`]: one side removes a string
//! from a TypeScript union (`type Mode = "fast" | "slow"`), the other adds that
//! string where a `Mode` is expected. Git merges both clean, but the result no
//! longer compiles (bead yonk-szjbb).
//!
//! The kind is the one for code out of step with a changed declaration: the
//! merge acts on a `BrokenReference` as if the name were gone.
//!
//! The union must be a top-level type alias of plain strings, in every version.
//! A use is a plain string that is
//!
//! - the value of a variable annotated with exactly that alias,
//! - the default value of such a parameter,
//! - an argument of a call of a top-level function with such a parameter,
//! - an argument of a call `k.run("slow")` of a method with such a parameter,
//!   where `k` is a parameter annotated with exactly the class of the method,
//! - checked by `satisfies` against exactly that alias,
//! - returned by a function whose written return type is exactly that alias,
//! - a key's value in an object literal in one of those places, where the type
//!   is an interface whose property has exactly that alias as its type,
//! - an element of an array literal that is the value of a variable annotated
//!   with exactly `Mode[]` or `readonly Mode[]`,
//! - compared (`===`, `!==`, `==`, `!=`) with a parameter annotated with exactly
//!   that alias, or
//! - a `case` of a `switch` on such a parameter.
//!
//! A comparison, a `switch` or a method call counts only when nothing between
//! the parameter and it mentions the parameter's name: any mention may shadow,
//! reassign or narrow it. With `"fast"` alone left in `Mode`, the second `m` of
//! `m === "fast" || m === "slow"` is a `never`, which compares with anything.
//!
//! The class must be a top-level one without type parameters or a base class,
//! and the method a public one with one declaration and no type parameters.
//!
//! Each name must be bound once in its file, at the top level or by a named
//! import, through a relative path, of what exactly one other file exports where
//! it declares it. Anything else is unknown, and unknown gives no finding: the
//! merge driver rejects a clean merge that has one.
//!
//! Not looked at: class fields, `new`, functions held in a variable, `as` (also
//! in `"slow" as const satisfies Mode`), assignments, the value of an arrow
//! function without a block, what async and generator functions return, and a
//! comparison of or a `switch` on anything but a parameter. Of arrays, not looked
//! at are the types `Array<Mode>`, `ReadonlyArray<Mode>` and tuples, arrays and
//! objects in an array, and an array that is a parameter's default, returned,
//! passed to a call or checked by `satisfies`. Of methods, not looked at are
//! calls on anything but a parameter (`const k: K`, `this`, `new K()`), abstract,
//! generic and derived classes, and static, private, protected, optional and
//! overloaded methods.
//!
//! The function or class of a call may be in a file that neither side changed.
//! With a repository to ask, that file is read once a union has lost a string
//! and the other side has added a call with it whose target no file of the merge
//! can be (bead yonk-1lp83.239). All such files are read at once. A second read
//! asks whether another file could be meant by an import a finding rests on
//! (`a.ts` for `./a` and `a/index.ts`). A path that could name two files stays
//! unknown, as do a barrel, a package, a path alias, a file that can't be read or
//! parsed, and an interface that only a further unchanged file declares.
//!
//! No syntax tree is read before the entities show that one side took a string
//! out of a type alias and the other side changed a file that has the string.

use super::keys_ecma::resolves_to;
use super::moved_import_ecma::not_shadowed;
use super::{
    enum_member_name, node_field, parse_with_tree, plain_string, walk, FileAnalysis, Finding,
    FindingKind, MergeSide, RepoFiles, BASE, MAX_FILE_BYTES, MERGED, OURS, THEIRS,
};
use crate::{EntityKind, Language};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use tree_sitter::{Node, Tree};

/// The most characters of a use that a message quotes.
const MAX_SHOWN: usize = 60;

/// Run this check over the analyzed files (see [`super::run`]). `changed` has
/// the path of every file of the merge, also of those not in `files`. Reads
/// `repo` at most twice, and only for a new use of a string a union lost.
pub(super) fn run(
    files: &[FileAnalysis],
    _opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
    changed: &HashSet<&str>,
    out: &mut Vec<Finding>,
) {
    let scripts: Vec<&FileAnalysis> = files.iter().filter(|f| is_typescript(f.lang)).collect();
    let mut world = World {
        files: scripts.iter().copied().map(File::Merge).collect(),
        modules: RefCell::default(),
        followed: RefCell::default(),
        changed: repo.map(|_| changed),
    };
    let mut candidates = Vec::new();
    for (home, f) in scripts.iter().enumerate() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            for (name, pieces) in changed_aliases(f, side.version()) {
                let users = users(&scripts, &pieces, side);
                if !users.is_empty() {
                    candidates.push(Candidate {
                        home,
                        name,
                        side,
                        users,
                    });
                }
            }
        }
    }
    let mut pending = Vec::new();
    for candidate in &candidates {
        world.report(candidate, &mut pending, out);
    }
    let Some(repo) = repo.filter(|_| !pending.is_empty()) else {
        return;
    };
    let wanted: BTreeSet<&String> = pending.iter().flat_map(|p| &p.targets).collect();
    let wanted: Vec<String> = wanted.into_iter().cloned().collect();
    let read = repo.read(&wanted);
    if read.len() != wanted.len() {
        return;
    }
    let texts: BTreeMap<String, Option<String>> = wanted.into_iter().zip(read).collect();
    pending.retain(|p| only_target(p, &texts).is_some());
    let known: BTreeMap<&str, &str> = pending
        .iter()
        .filter_map(|p| only_target(p, &texts))
        .collect();
    let known = known.into_iter().filter_map(|(p, s)| File::from_repo(p, s));
    world.files.extend(known);
    let found = pending
        .iter()
        .filter_map(|p| world.report_pending(p, &texts))
        .collect();
    out.extend(not_shadowed(files, Some(repo), found));
}

fn is_typescript(lang: Language) -> bool {
    matches!(lang, Language::TypeScript | Language::Tsx)
}

/// The one file of `texts` that the import of `pending` can name, with its text.
/// `None` if there is none or a second one.
fn only_target<'t>(
    pending: &Pending,
    texts: &'t BTreeMap<String, Option<String>>,
) -> Option<(&'t str, &'t str)> {
    let mut standing = pending.targets.iter().filter_map(|path| {
        let (path, text) = texts.get_key_value(path)?;
        Some((path.as_str(), text.as_deref()?))
    });
    standing.next().filter(|_| standing.next().is_none())
}

/// The extensions a file may have that an import names without one.
const EXTENSIONS: [&str; 9] = ["ts", "tsx", "d.ts", "mts", "cts", "js", "jsx", "mjs", "cjs"];

/// Every path that the relative import `source` in the file at `importer` may
/// name: a file, or the `index` of a directory. `None` for a package, a path
/// alias and a path out of the repository.
fn targets(importer: &str, source: &str) -> Option<Vec<String>> {
    if !(matches!(source, "." | "..") || source.starts_with("./") || source.starts_with("../")) {
        return None;
    }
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
    let path = parts.join("/");
    parts.push("index");
    let mut stems = vec![parts.join("/")];
    if !matches!(source.rsplit('/').next(), Some("" | "." | "..")) {
        // `./k.js` names `k.ts`.
        let stem = path
            .rsplit_once('.')
            .filter(|(_, extension)| EXTENSIONS.contains(extension))
            .map_or(path.as_str(), |(stem, _)| stem);
        stems.push(stem.to_string());
    }
    let with_extensions = |stem: &String| EXTENSIONS.map(|e| format!("{stem}.{e}"));
    Some(stems.iter().flat_map(with_extensions).collect())
}

/// A file this check looks at.
enum File<'f, 'a> {
    Merge(&'f FileAnalysis<'a>),
    /// One the merge did not change, so the same in all four versions.
    Repo {
        path: &'f str,
        lang: Language,
        src: &'f str,
    },
}

impl<'f> File<'f, '_> {
    /// The unchanged file at `path`; `None` if it is too large or not
    /// TypeScript.
    fn from_repo(path: &'f str, src: &'f str) -> Option<Self> {
        let lang = Language::from_path(Path::new(path)).filter(|l| is_typescript(*l))?;
        (src.len() <= MAX_FILE_BYTES).then_some(File::Repo { path, lang, src })
    }

    fn path(&self) -> Option<&'f str> {
        match self {
            File::Merge(f) => f.path,
            File::Repo { path, .. } => Some(path),
        }
    }

    fn src(&self, v: usize) -> &'f str {
        match self {
            File::Merge(f) => f.src[v],
            File::Repo { src, .. } => src,
        }
    }

    /// What version `v` says. `None` with a syntax error.
    fn module(&self, v: usize) -> Option<Module<'f>> {
        let src = self.src(v);
        match self {
            // Also a version without the file.
            _ if src.is_empty() => Some(Module::default()),
            File::Merge(f) if f.tree_ok(v) => Some(Module::new(&*f.tree(v)?, src)),
            File::Merge(_) => None,
            File::Repo { lang, .. } => {
                let tree = parse_with_tree(*lang, src).ok()?.tree;
                (!tree.root_node().has_error()).then(|| Module::new(&tree, src))
            }
        }
    }
}

/// A type alias that `side` may have removed a string from.
struct Candidate<'f> {
    /// The index of its file.
    home: usize,
    name: &'f str,
    side: MergeSide,
    /// The files the other side changed that may use such a string.
    users: Vec<usize>,
}

/// A new use of a string that a union lost, in a call whose target no file of
/// the merge can be.
struct Pending<'c, 'f> {
    candidate: &'c Candidate<'f>,
    /// The index of the file with the call, and that of the use in its sites.
    file: usize,
    site: usize,
    /// The paths that the import of the target may name.
    targets: Vec<String>,
}

/// The type aliases of `f` that version `x` changed, each with the quoted
/// pieces of its base text that are gone, by their entities alone.
fn changed_aliases<'f>(f: &'f FileAnalysis, x: usize) -> Vec<(&'f str, Vec<&'f str>)> {
    if f.src[x] == f.src[BASE] {
        return Vec::new();
    }
    let aliases = |v: usize| {
        f.entities[v]
            .iter()
            .filter(|e| e.kind == EntityKind::Type)
            .filter_map(move |e| Some((e.name.as_str(), f.src[v].get(e.span.clone())?)))
    };
    let now: HashMap<&str, &str> = aliases(x).collect();
    let mut out = Vec::new();
    for (name, before) in aliases(BASE) {
        let Some(after) = now.get(name).filter(|after| **after != before) else {
            continue;
        };
        if !declares_type(before, name) || !declares_type(after, name) {
            continue;
        }
        let kept: HashSet<&str> = after.split(['"', '\'']).collect();
        let gone: Vec<&str> = before
            .split(['"', '\''])
            .filter(|piece| !piece.is_empty() && !kept.contains(piece))
            .collect();
        if !gone.is_empty() {
            out.push((name, gone));
        }
    }
    out
}

/// Whether `text` seems to declare the type alias `name`.
fn declares_type(text: &str, name: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    text.split("type").skip(1).any(|rest| {
        rest.starts_with(char::is_whitespace)
            && rest
                .trim_start()
                .strip_prefix(name)
                .is_some_and(|after| !after.starts_with(word))
    })
}

/// The files that the side other than `side` changed and whose merged text has
/// one of `pieces` in quotes.
fn users(files: &[&FileAnalysis], pieces: &[&str], side: MergeSide) -> Vec<usize> {
    let (x, y) = (side.version(), side.other().version());
    let changed: Vec<usize> = files
        .iter()
        .enumerate()
        .filter(|(_, f)| f.src[y] != f.src[BASE] && f.src[MERGED] != f.src[x])
        .map(|(i, _)| i)
        .collect();
    if changed.is_empty() {
        return changed;
    }
    let quoted: Vec<String> = pieces
        .iter()
        .flat_map(|p| [format!("\"{p}\""), format!("'{p}'")])
        .collect();
    let uses = |file: &usize| {
        files.get(*file).is_some_and(|f| {
            let merged = f.src[MERGED];
            quoted.iter().any(|q| merged.contains(q)) && !merged.contains("@ts-nocheck")
        })
    };
    changed.into_iter().filter(uses).collect()
}

/// What a top-level declaration says, as far as this check can read it.
enum Shape<'s> {
    /// A type alias: the strings of its union. `None`: another type.
    Alias(Option<Vec<&'s str>>),
    /// An interface: the type name of each property. `None`: another type.
    Interface(HashMap<&'s str, Option<&'s str>>),
    /// A function: the type name of each parameter. `None`: another type.
    Function(Vec<Option<&'s str>>),
    /// A class: what [`parameters`] says of each method. `None`: a member that
    /// can't be called, or not surely with those types.
    Class(HashMap<&'s str, Option<Vec<Option<&'s str>>>>),
}

struct Decl<'s> {
    /// Exported under its own name by its own statement.
    exported: bool,
    shape: Shape<'s>,
}

/// Where a value stands, which gives its type.
#[derive(Clone, Copy, PartialEq)]
enum Place<'s> {
    /// Annotated with this type name.
    Type(&'s str),
    /// The argument at `index` of a call of `function`.
    Argument { function: &'s str, index: usize },
    /// The argument at `index` of a call of `method` on a parameter annotated
    /// with the type name `class`.
    Method {
        class: &'s str,
        method: &'s str,
        index: usize,
    },
    /// Checked by `satisfies` against this type name.
    Satisfies(&'s str),
    /// Returned by a function with this return type.
    Returned(&'s str),
    /// Compared with a parameter annotated with this type name.
    Compared(&'s str),
    /// A `case` of a `switch` on a parameter annotated with this type name.
    Case(&'s str),
    /// An element of an array literal whose variable is annotated as an array
    /// of this type name.
    Element(&'s str),
}

/// A plain string in a place with a type.
struct Site<'s> {
    /// The variable or parameter it is the whole value of, or an object with it.
    /// Empty for any other place, so that renaming a function, a parameter or the
    /// variable of an array makes no old use look new.
    owner: &'s str,
    place: Place<'s>,
    /// The key it has in an object literal in that place.
    key: Option<&'s str>,
    value: &'s str,
    /// How a message quotes it.
    shown: String,
    /// This use is no error, or may be none: a comment turns off type errors
    /// here, or the parameter it is about may be narrowed. Kept all the same, as
    /// [`Module::count`] must see the uses that were there before.
    silenced: bool,
}

impl Site<'_> {
    fn same(&self, other: &Site) -> bool {
        (self.owner, self.place, self.key, self.value)
            == (other.owner, other.place, other.key, other.value)
    }
}

/// What this check needs from one version of a file. It borrows only the
/// source text, so that one syntax tree at a time is held.
#[derive(Default)]
struct Module<'s> {
    /// How often each name is bound anywhere in the file.
    bound: HashMap<&'s str, usize>,
    /// The top-level declarations.
    decls: HashMap<&'s str, Decl<'s>>,
    /// The module and the name there of each named import, by local name.
    imports: HashMap<&'s str, (&'s str, &'s str)>,
    sites: Vec<Site<'s>>,
}

impl<'s> Module<'s> {
    fn new(tree: &Tree, src: &'s str) -> Self {
        let mut out = Module::default();
        // Where each name was last mentioned. The walk is in source order, and
        // sees a comparison, `switch` or call before its operands.
        let mut seen: HashMap<&'s str, usize> = HashMap::new();
        walk(tree, |node| {
            for name in bound_names(node, src) {
                *out.bound.entry(name).or_default() += 1;
                // For a class, whose name is no `identifier`.
                seen.insert(name, node.start_byte());
            }
            match node.kind() {
                "identifier"
                | "shorthand_property_identifier"
                | "shorthand_property_identifier_pattern" => {
                    if let Some(name) = src.get(node.byte_range()) {
                        seen.insert(name, node.start_byte());
                    }
                }
                "type_alias_declaration"
                | "interface_declaration"
                | "function_declaration"
                | "class_declaration" => out.add_decl(node, src),
                "import_specifier" => out.add_import(node, src),
                "variable_declarator" | "required_parameter" => out.add_annotated(node, src),
                "call_expression" => out.add_call(node, &seen, src),
                "satisfies_expression" => out.add_satisfies(node, src),
                "return_statement" => out.add_return(node, src),
                "binary_expression" => out.add_comparison(node, &seen, src),
                "switch_statement" => out.add_switch(node, &seen, src),
                _ => {}
            }
        });
        out
    }

    fn add_decl(&mut self, node: Node, src: &'s str) {
        let Some(parent) = node.parent() else {
            return;
        };
        let export = parent.kind() == "export_statement";
        let outer = if export {
            parent.parent()
        } else {
            Some(parent)
        };
        if outer.map(|o| o.kind()) != Some("program") {
            return;
        }
        let Some(name) = node_field(node, "name", src) else {
            return;
        };
        let shape = match node.kind() {
            "type_alias_declaration" => Shape::Alias(union_members(node, src)),
            "interface_declaration" => Shape::Interface(properties(node, src)),
            "function_declaration" => Shape::Function(parameters(node, src)),
            "class_declaration" => Shape::Class(methods(node, src)),
            _ => return,
        };
        let mut cursor = parent.walk();
        let default = parent.children(&mut cursor).any(|c| c.kind() == "default");
        let exported = export && !default;
        self.decls.insert(name, Decl { exported, shape });
    }

    fn add_import(&mut self, spec: Node, src: &'s str) {
        let mut statement = spec;
        while statement.kind() != "import_statement" {
            let Some(parent) = statement.parent() else {
                return;
            };
            statement = parent;
        }
        let source = statement
            .child_by_field_name("source")
            .and_then(|s| plain_string(s, src));
        if let (Some(name), Some(source)) = (node_field(spec, "name", src), source) {
            let local = node_field(spec, "alias", src).unwrap_or(name);
            self.imports.insert(local, (source, name));
        }
    }

    /// The uses in a variable or parameter with a type and a value, or in the
    /// array literal of a variable with an array type.
    fn add_annotated(&mut self, node: Node, src: &'s str) {
        let Some(value) = node.child_by_field_name("value") else {
            return;
        };
        let variable = node.kind() == "variable_declarator";
        let text = src.get(node.byte_range()).unwrap_or("");
        let shown = || {
            let keyword = node.parent().filter(|_| variable);
            match keyword.and_then(|p| p.child(0)).map(|k| k.kind()) {
                Some(keyword @ ("const" | "let" | "var")) => shorten(&format!("{keyword} {text}")),
                _ => shorten(text),
            }
        };
        if variable && value.kind() == "array" {
            let name = node.child_by_field_name("name");
            if name.is_some_and(|n| n.kind() == "identifier") {
                if let Some(ty) = element_type(node, src) {
                    self.add_strings(&children(value), node, Place::Element(ty), &shown, src);
                }
            }
            return;
        }
        let Some(ty) = annotated_type(node, src) else {
            return;
        };
        let field = if variable { "name" } else { "pattern" };
        let Some(owner) = node_field(node, field, src) else {
            return;
        };
        self.add_value(value, node, owner, Place::Type(ty), &shown, src);
    }

    /// The uses among the `elements` of an array literal: the plain strings. An
    /// object isn't looked into.
    fn add_strings(
        &mut self,
        elements: &[Node],
        site: Node,
        place: Place<'s>,
        shown: &dyn Fn() -> String,
        src: &'s str,
    ) {
        let values: Vec<&'s str> = elements
            .iter()
            .filter_map(|e| plain_string(*e, src))
            .collect();
        if values.is_empty() {
            return;
        }
        let silenced = silenced(site, src);
        // Once: a long array has as many strings as it has text to shorten.
        let shown = shown();
        for value in values {
            self.sites.push(Site {
                owner: "",
                place,
                key: None,
                value,
                shown: shown.clone(),
                silenced,
            });
        }
    }

    /// The uses in the arguments of a call of a plain name, or of a method of a
    /// parameter. `seen` has the start of the last mention of each name before
    /// `call`.
    fn add_call(&mut self, call: Node, seen: &HashMap<&'s str, usize>, src: &'s str) {
        let (Some(function), Some(arguments)) = (
            call.child_by_field_name("function"),
            call.child_by_field_name("arguments"),
        ) else {
            return;
        };
        if arguments.kind() != "arguments" || call.child_by_field_name("type_arguments").is_some() {
            return;
        }
        let arguments = children(arguments);
        match function.kind() {
            "identifier" => {
                let Some(function) = src.get(function.byte_range()) else {
                    return;
                };
                let place = |index| Place::Argument { function, index };
                self.add_arguments(call, &arguments, &place, src);
            }
            "member_expression" => {
                // Most calls end here, before the walk up to the parameter.
                if !arguments
                    .iter()
                    .any(|a| matches!(a.kind(), "string" | "object"))
                {
                    return;
                }
                let Some((class, method, narrowed)) = method_call(call, function, seen, src) else {
                    return;
                };
                let first = self.sites.len();
                let place = |index| Place::Method {
                    class,
                    method,
                    index,
                };
                self.add_arguments(call, &arguments, &place, src);
                for site in self.sites.iter_mut().skip(first) {
                    site.silenced |= narrowed;
                }
            }
            _ => {}
        }
    }

    /// The uses in `arguments` of `call`, up to a spread one.
    fn add_arguments(
        &mut self,
        call: Node,
        arguments: &[Node],
        place: &dyn Fn(usize) -> Place<'s>,
        src: &'s str,
    ) {
        let shown = || shorten(src.get(call.byte_range()).unwrap_or(""));
        for (index, argument) in arguments.iter().enumerate() {
            if argument.kind() == "spread_element" {
                return;
            }
            self.add_value(*argument, call, "", place(index), &shown, src);
        }
    }

    /// The uses in a value that `satisfies` checks against a plain type name.
    fn add_satisfies(&mut self, node: Node, src: &'s str) {
        let parts = children(node);
        let [value, ty] = parts.as_slice() else {
            return;
        };
        if ty.kind() != "type_identifier" {
            return;
        }
        let Some(ty) = src.get(ty.byte_range()) else {
            return;
        };
        let shown = || shorten(src.get(node.byte_range()).unwrap_or(""));
        self.add_value(*value, node, "", Place::Satisfies(ty), &shown, src);
    }

    /// The uses in what a function with a return type returns.
    fn add_return(&mut self, node: Node, src: &'s str) {
        let Some(value) = children(node).into_iter().next() else {
            return;
        };
        if !matches!(value.kind(), "string" | "object") {
            return;
        }
        let Some(ty) = return_type(node, src) else {
            return;
        };
        let shown = || {
            let text = src.get(node.byte_range()).unwrap_or("");
            shorten(text.trim_end_matches(';'))
        };
        self.add_value(value, node, "", Place::Returned(ty), &shown, src);
    }

    /// The use in a comparison of a parameter with a plain string. `seen` has
    /// the start of the last mention of each name before `node`.
    fn add_comparison(&mut self, node: Node, seen: &HashMap<&'s str, usize>, src: &'s str) {
        let operator = node.child_by_field_name("operator").map(|o| o.kind());
        let (Some("===" | "!==" | "==" | "!="), Some(left), Some(right)) = (
            operator,
            node.child_by_field_name("left"),
            node.child_by_field_name("right"),
        ) else {
            return;
        };
        let (name, value) = match (left.kind(), right.kind()) {
            ("identifier", "string") => (left, right),
            ("string", "identifier") => (right, left),
            _ => return,
        };
        let (Some(name), Some(value)) = (src.get(name.byte_range()), plain_string(value, src))
        else {
            return;
        };
        let Some((ty, narrowed)) = parameter_type(node, name, seen, src) else {
            return;
        };
        self.sites.push(Site {
            owner: "",
            place: Place::Compared(ty),
            key: None,
            value,
            shown: shorten(src.get(node.byte_range()).unwrap_or("")),
            silenced: narrowed || silenced(node, src),
        });
    }

    /// The uses in the cases of a `switch` on a parameter. `seen` has the start
    /// of the last mention of each name before `node`. TypeScript compares each
    /// case with the type at the `switch`, so an earlier case narrows nothing.
    fn add_switch(&mut self, node: Node, seen: &HashMap<&'s str, usize>, src: &'s str) {
        let (Some(subject), Some(body)) = (
            node.child_by_field_name("value"),
            node.child_by_field_name("body"),
        ) else {
            return;
        };
        let subject = children(subject);
        let [subject] = subject.as_slice() else {
            return;
        };
        if subject.kind() != "identifier" {
            return;
        }
        let cases: Vec<(&'s str, &'s str)> = children(body)
            .into_iter()
            .filter(|c| c.kind() == "switch_case")
            .filter_map(|c| {
                let value = c.child_by_field_name("value")?;
                Some((plain_string(value, src)?, src.get(value.byte_range())?))
            })
            .collect();
        if cases.is_empty() {
            return;
        }
        let Some((ty, narrowed)) = src
            .get(subject.byte_range())
            .and_then(|name| parameter_type(node, name, seen, src))
        else {
            return;
        };
        let silenced = narrowed || silenced(node, src);
        for (value, text) in cases {
            self.sites.push(Site {
                owner: "",
                place: Place::Case(ty),
                key: None,
                value,
                shown: shorten(&format!("case {text}:")),
                silenced,
            });
        }
    }

    /// The uses in `value`: itself when it is a plain string, or the plain
    /// strings of an object literal whose keys are all known and different.
    fn add_value(
        &mut self,
        value: Node,
        site: Node,
        owner: &'s str,
        place: Place<'s>,
        shown: &dyn Fn() -> String,
        src: &'s str,
    ) {
        let mut found = Vec::new();
        match value.kind() {
            "string" => {
                if let Some(value) = plain_string(value, src) {
                    found.push((None, value, shown()));
                }
            }
            "object" => {
                let mut keys = HashSet::new();
                for member in children(value) {
                    let key = match member.kind() {
                        "pair" => member.child_by_field_name("key"),
                        "method_definition" => member.child_by_field_name("name"),
                        "shorthand_property_identifier" => Some(member),
                        _ => None,
                    };
                    let Some(key) = key.and_then(|k| key_name(k, src)) else {
                        return;
                    };
                    if !keys.insert(key) {
                        return;
                    }
                    let value = member.child_by_field_name("value");
                    if let Some(value) = value.and_then(|v| plain_string(v, src)) {
                        let pair = src.get(member.byte_range()).unwrap_or("");
                        found.push((Some(key), value, shorten(pair)));
                    }
                }
            }
            _ => {}
        }
        if found.is_empty() {
            return;
        }
        let silenced = silenced(site, src);
        for (key, value, shown) in found {
            self.sites.push(Site {
                owner,
                place,
                key,
                value,
                shown,
                silenced,
            });
        }
    }

    /// The top-level declaration of `name`, if nothing else binds the name.
    fn decl(&self, name: &str) -> Option<&Decl<'s>> {
        (self.bound.get(name) == Some(&1)).then_some(())?;
        self.decls.get(name)
    }

    /// The module and the name there of the named import `name`, if nothing else
    /// binds the name.
    fn import(&self, name: &str) -> Option<(&'s str, &'s str)> {
        (self.bound.get(name) == Some(&1)).then_some(())?;
        self.imports.get(name).copied()
    }

    /// The strings of the union `name`.
    fn union(&self, name: &str) -> Option<&[&'s str]> {
        match &self.decl(name)?.shape {
            Shape::Alias(members) => members.as_deref(),
            _ => None,
        }
    }

    /// How many sites are the same use as `site`.
    fn count(&self, site: &Site) -> usize {
        self.sites.iter().filter(|s| s.same(site)).count()
    }
}

/// The named children of `node` that are no comments.
fn children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|n| !is_comment(*n))
        .collect()
}

fn is_comment(node: Node) -> bool {
    matches!(node.kind(), "comment" | "html_comment")
}

/// `text` on one line, cut to [`MAX_SHOWN`] characters.
fn shorten(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut line = words.join(" ");
    if let Some((cut, _)) = line.char_indices().nth(MAX_SHOWN) {
        line.truncate(cut);
        line.push('…');
    }
    line
}

/// The type name `node` is annotated with, when it is nothing but a name.
fn annotated_type<'s>(node: Node, src: &'s str) -> Option<&'s str> {
    type_name(node.child_by_field_name("type")?, src)
}

/// The type name in `annotation`, when it is nothing but a name.
fn type_name<'s>(annotation: Node, src: &'s str) -> Option<&'s str> {
    let ty = *children(annotation).first()?;
    let plain = annotation.kind() == "type_annotation" && ty.kind() == "type_identifier";
    plain.then(|| src.get(ty.byte_range()))?
}

/// The type name `ty` when `node` is annotated with exactly `ty[]` or
/// `readonly ty[]`.
fn element_type<'s>(node: Node, src: &'s str) -> Option<&'s str> {
    let annotation = node.child_by_field_name("type")?;
    if annotation.kind() != "type_annotation" {
        return None;
    }
    let mut array = *children(annotation).first()?;
    if array.kind() == "readonly_type" {
        array = *children(array).first()?;
    }
    if array.kind() != "array_type" {
        return None;
    }
    let ty = *children(array).first()?;
    (ty.kind() == "type_identifier").then(|| src.get(ty.byte_range()))?
}

/// The return type name of the function that `statement` returns from. `None`
/// for another type and for an async or generator function.
fn return_type<'s>(statement: Node, src: &'s str) -> Option<&'s str> {
    let mut function = statement.parent()?;
    loop {
        match function.kind() {
            "function_declaration"
            | "function_expression"
            | "arrow_function"
            | "method_definition" => break,
            "generator_function" | "generator_function_declaration" => return None,
            _ => function = function.parent()?,
        }
    }
    let ty = type_name(function.child_by_field_name("return_type")?, src)?;
    let mut cursor = function.walk();
    let wrapped = function
        .children(&mut cursor)
        .any(|c| matches!(c.kind(), "async" | "*"));
    (!wrapped).then_some(ty)
}

/// The type name of the parameter that `name` at `node` means, and whether the
/// name may mean something else or be narrowed there: `seen`, the start of the
/// last mention of each name before `node`, has one after the parameter.
fn parameter_type<'s>(
    node: Node,
    name: &str,
    seen: &HashMap<&'s str, usize>,
    src: &'s str,
) -> Option<(&'s str, bool)> {
    let (parameter, repeated) = used_parameter(node, name, src)?;
    let ty = annotated_type(parameter, src)?;
    let declared = parameter
        .child_by_field_name("pattern")
        .map(|p| p.start_byte());
    Some((ty, repeated || seen.get(name).copied() != declared))
}

/// The class and method names of a `call` of `function`, `parameter.method`,
/// and whether the parameter may be narrowed (see [`parameter_type`]).
fn method_call<'s>(
    call: Node,
    function: Node,
    seen: &HashMap<&'s str, usize>,
    src: &'s str,
) -> Option<(&'s str, &'s str, bool)> {
    let object = function.child_by_field_name("object")?;
    let property = function.child_by_field_name("property")?;
    if object.kind() != "identifier" || property.kind() != "property_identifier" {
        return None;
    }
    let name = src.get(object.byte_range())?;
    let method = src.get(property.byte_range())?;
    let (class, narrowed) = parameter_type(call, name, seen, src)?;
    Some((class, method, narrowed))
}

/// The parameter `name` of the nearest function with one whose body has `node`,
/// and whether `node` is in the last part of a `for`, which runs after the body.
fn used_parameter<'t>(node: Node<'t>, name: &str, src: &str) -> Option<(Node<'t>, bool)> {
    let mut repeated = false;
    let mut child = node;
    while let Some(parent) = child.parent() {
        let is = |field: &str| parent.child_by_field_name(field) == Some(child);
        repeated |= parent.kind() == "for_statement" && is("increment");
        if let Some(list) = parent.child_by_field_name("parameters") {
            let found = children(list).into_iter().find(|parameter| {
                parameter.child_by_field_name("pattern").is_some_and(|p| {
                    p.kind() == "identifier" && src.get(p.byte_range()) == Some(name)
                })
            });
            if let Some(parameter) = found.filter(|_| is("body")) {
                return Some((parameter, repeated));
            }
        }
        child = parent;
    }
    None
}

/// The name of a key written as a plain name or string.
fn key_name<'s>(key: Node, src: &'s str) -> Option<&'s str> {
    match key.kind() {
        "shorthand_property_identifier" => src.get(key.byte_range()),
        "property_identifier" | "string" => enum_member_name(key, src),
        _ => None,
    }
    .filter(|name| !name.contains('\\'))
}

/// The members of a type alias for a union of plain strings.
fn union_members<'s>(node: Node, src: &'s str) -> Option<Vec<&'s str>> {
    if node.child_by_field_name("type_parameters").is_some() {
        return None;
    }
    let mut out = Vec::new();
    let mut stack = vec![node.child_by_field_name("value")?];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "union_type" => stack.extend(children(node)),
            "literal_type" => out.push(plain_string(*children(node).first()?, src)?),
            _ => return None,
        }
    }
    Some(out)
}

/// The type name of each property of an interface; `None` for any other type
/// and for a name with two members.
fn properties<'s>(node: Node, src: &'s str) -> HashMap<&'s str, Option<&'s str>> {
    let mut out = HashMap::new();
    let body = node.child_by_field_name("body");
    for member in body.map(children).unwrap_or_default() {
        let name = member.child_by_field_name("name");
        let Some(name) = name.and_then(|n| key_name(n, src)) else {
            continue;
        };
        let ty = match member.kind() {
            "property_signature" => annotated_type(member, src),
            _ => None,
        };
        out.entry(name).and_modify(|t| *t = None).or_insert(ty);
    }
    out
}

/// The type name of each parameter of a function; `None` for any other type
/// and for a rest parameter. Empty with a `this` parameter.
fn parameters<'s>(node: Node, src: &'s str) -> Vec<Option<&'s str>> {
    let mut out = Vec::new();
    let list = node.child_by_field_name("parameters");
    for parameter in list.map(children).unwrap_or_default() {
        let pattern = parameter.child_by_field_name("pattern");
        match pattern.map(|p| p.kind()) {
            Some("this") => return Vec::new(),
            None | Some("rest_pattern") => out.push(None),
            _ => out.push(annotated_type(parameter, src)),
        }
    }
    out
}

/// The parameters of each method of a class that a call on an instance surely
/// means; `None` for any other member and for a name with two members. Empty for
/// a class with type parameters or a base class.
fn methods<'s>(node: Node, src: &'s str) -> HashMap<&'s str, Option<Vec<Option<&'s str>>>> {
    let mut out = HashMap::new();
    let derived = children(node)
        .into_iter()
        .filter(|c| c.kind() == "class_heritage")
        .flat_map(children)
        .any(|c| c.kind() == "extends_clause");
    if derived || node.child_by_field_name("type_parameters").is_some() {
        return out;
    }
    let body = node.child_by_field_name("body");
    for member in body.map(children).unwrap_or_default() {
        let name = member.child_by_field_name("name");
        let Some(name) = name.and_then(|n| enum_member_name(n, src)) else {
            continue;
        };
        let types = is_plain_method(member, name, src).then(|| parameters(member, src));
        out.entry(name).and_modify(|t| *t = None).or_insert(types);
    }
    out
}

/// Whether the class member `name` is a public instance method without type
/// parameters. An overload has no body, so it is none.
fn is_plain_method(member: Node, name: &str, src: &str) -> bool {
    let mut cursor = member.walk();
    // `k.constructor` is a `Function`, which takes any argument.
    member.kind() == "method_definition"
        && name != "constructor"
        && member.child_by_field_name("type_parameters").is_none()
        && !member.children(&mut cursor).any(|c| match c.kind() {
            "static" | "get" | "set" | "?" => true,
            "accessibility_modifier" => src.get(c.byte_range()) != Some("public"),
            _ => false,
        })
}

/// The names `node` itself binds, as a value or a type. Too many only make a
/// name unknown.
fn bound_names<'s>(node: Node, src: &'s str) -> Vec<&'s str> {
    let field = |name: &str| node.child_by_field_name(name).into_iter().collect();
    let mut stack: Vec<Node> = match node.kind() {
        "class"
        | "class_declaration"
        | "abstract_class_declaration"
        | "interface_declaration"
        | "enum_declaration"
        | "type_alias_declaration"
        | "function_declaration"
        | "function_expression"
        | "function_signature"
        | "generator_function"
        | "generator_function_declaration"
        | "internal_module"
        | "module"
        | "type_parameter"
        | "mapped_type_clause"
        | "variable_declarator" => field("name"),
        "required_parameter" | "optional_parameter" => field("pattern"),
        "arrow_function" | "catch_clause" => field("parameter"),
        "for_in_statement" => field("left"),
        "import_specifier" => match node.child_by_field_name("alias") {
            Some(alias) => vec![alias],
            None => field("name"),
        },
        "infer_type"
        | "import_clause"
        | "namespace_import"
        | "import_require_clause"
        | "import_alias" => children(node).into_iter().take(1).collect(),
        _ => return Vec::new(),
    };
    let mut out = Vec::new();
    while let Some(node) = stack.pop() {
        match node.kind() {
            "identifier" | "type_identifier" | "shorthand_property_identifier_pattern" => {
                out.extend(src.get(node.byte_range()));
            }
            "assignment_pattern" | "object_assignment_pattern" => {
                stack.extend(node.child_by_field_name("left"));
            }
            "pair_pattern" => stack.extend(node.child_by_field_name("value")),
            "array_pattern" | "object_pattern" | "rest_pattern" => stack.extend(children(node)),
            _ => {}
        }
    }
    out
}

/// Whether type errors at `site` are turned off, by a comment in its statement
/// or right above it, or `site` is in a namespace or a `declare`.
fn silenced(site: Node, src: &str) -> bool {
    let mut statement = None;
    let mut node = site;
    while let Some(parent) = node.parent() {
        match parent.kind() {
            "internal_module" | "module" | "ambient_declaration" => return true,
            "program" | "statement_block" | "class_body" => {
                statement.get_or_insert(node);
            }
            _ => {}
        }
        node = parent;
    }
    let Some(statement) = statement else {
        return true;
    };
    let mut first = statement;
    while let Some(comment) = first.prev_sibling().filter(|n| is_comment(*n)) {
        first = comment;
    }
    src.get(first.start_byte()..statement.end_byte())
        .map_or(true, |text| {
            text.contains("@ts-ignore") || text.contains("@ts-expect-error")
        })
}

/// The files of the merge, then those read from the repository, and what was
/// read of them so far.
struct World<'f, 'a> {
    files: Vec<File<'f, 'a>>,
    modules: RefCell<Modules<'f>>,
    /// The imports that the last [`World::type_of`] followed.
    followed: RefCell<Vec<Followed<'f>>>,
    /// The path of every file of the merge, if there is a repository to ask.
    changed: Option<&'f HashSet<&'f str>>,
}

/// An import: the index of its file, its path, and the index of the file it names.
type Followed<'s> = (usize, &'s str, usize);

/// What was read, by file and version. `None`: unknown.
type Modules<'s> = HashMap<(usize, usize), Option<Rc<Module<'s>>>>;

/// A top-level declaration: its file, what was read of that, and its name.
type Found<'s> = (usize, Rc<Module<'s>>, &'s str);

impl<'s> World<'s, '_> {
    fn path(&self, file: usize) -> Option<&'s str> {
        self.files.get(file)?.path()
    }

    /// Version `v` of `file`, read once.
    fn module(&self, file: usize, v: usize) -> Option<Rc<Module<'s>>> {
        if let Some(known) = self.modules.borrow().get(&(file, v)) {
            return known.clone();
        }
        let module = self.files.get(file).and_then(|f| f.module(v)).map(Rc::new);
        self.modules.borrow_mut().insert((file, v), module.clone());
        module
    }

    /// The declaration that `name` means at the top level of the merged `file`.
    fn resolve(&self, file: usize, name: &'s str) -> Option<Found<'s>> {
        let module = self.module(file, MERGED)?;
        if module.decl(name).is_some() {
            return Some((file, module, name));
        }
        let (source, exported) = module.import(name)?;
        let importer = self.path(file);
        let mut homes = self.files.iter().enumerate().filter(|(_, f)| {
            !f.src(MERGED).is_empty() && resolves_to(importer, source, f.path()) == Some(true)
        });
        let (home, _) = homes.next()?;
        if homes.next().is_some() {
            return None;
        }
        self.followed.borrow_mut().push((file, source, home));
        let module = self.module(home, MERGED)?;
        module.decl(exported).filter(|d| d.exported)?;
        Some((home, module, exported))
    }

    /// The paths that may have the function or class `site` of the merged `file`
    /// calls, if it is imported and none of them is a file of the merge.
    fn unread(&self, file: usize, module: &Module<'s>, site: &Site<'s>) -> Option<Vec<String>> {
        let changed = self.changed?;
        let (Place::Argument { function: name, .. } | Place::Method { class: name, .. }) =
            site.place
        else {
            return None;
        };
        let (source, _) = module.import(name)?;
        let targets = targets(self.path(file)?, source)?;
        let unchanged = !targets.iter().any(|t| changed.contains(t.as_str()));
        unchanged.then_some(targets)
    }

    /// The file and name of the declaration of the type that `site` of the
    /// merged `file` must have.
    fn type_of(&self, file: usize, site: &Site<'s>) -> Option<(usize, &'s str)> {
        self.followed.borrow_mut().clear();
        let (mut file, mut ty) = match site.place {
            Place::Type(ty)
            | Place::Satisfies(ty)
            | Place::Returned(ty)
            | Place::Compared(ty)
            | Place::Case(ty)
            | Place::Element(ty) => (file, ty),
            Place::Argument { function, index } => {
                let (home, module, name) = self.resolve(file, function)?;
                let Shape::Function(types) = &module.decl(name)?.shape else {
                    return None;
                };
                (home, (*types.get(index)?)?)
            }
            Place::Method {
                class,
                method,
                index,
            } => {
                let (home, module, name) = self.resolve(file, class)?;
                let Shape::Class(methods) = &module.decl(name)?.shape else {
                    return None;
                };
                let types = methods.get(method)?.as_ref()?;
                (home, (*types.get(index)?)?)
            }
        };
        if let Some(key) = site.key {
            let (home, module, name) = self.resolve(file, ty)?;
            let Shape::Interface(types) = &module.decl(name)?.shape else {
                return None;
            };
            (file, ty) = (home, (*types.get(key)?)?);
        }
        let (home, _, name) = self.resolve(file, ty)?;
        Some((home, name))
    }

    /// Report the uses of the strings `c` lost. Those that need a file outside
    /// the merge go to `pending`.
    fn report<'c>(
        &self,
        c: &'c Candidate<'s>,
        pending: &mut Vec<Pending<'c, 's>>,
        out: &mut Vec<Finding>,
    ) {
        // Every version must be readable.
        let union = |v: usize| Some(self.module(c.home, v)?.union(c.name)?.to_vec());
        let [Some(base), Some(ours), Some(theirs), Some(merged)] =
            [BASE, OURS, THEIRS, MERGED].map(union)
        else {
            return;
        };
        let (with, without) = match c.side {
            MergeSide::Ours => (theirs, ours),
            MergeSide::Theirs => (ours, theirs),
        };
        let mut removed = base;
        removed.retain(|m| with.contains(m) && !without.contains(m) && !merged.contains(m));
        if removed.is_empty() {
            return;
        }
        for &file in &c.users {
            self.report_file(c, &removed, file, pending, out);
        }
    }

    /// Report the uses of `removed` that the other side added to `file`.
    fn report_file<'c>(
        &self,
        c: &'c Candidate<'s>,
        removed: &[&str],
        file: usize,
        pending: &mut Vec<Pending<'c, 's>>,
        out: &mut Vec<Finding>,
    ) {
        let Some(merged) = self.module(file, MERGED) else {
            return;
        };
        let (x, y) = (c.side.version(), c.side.other().version());
        for (index, site) in merged.sites.iter().enumerate() {
            if site.silenced || !removed.contains(&site.value) {
                continue;
            }
            let targets = if self.type_of(file, site) == Some((c.home, c.name)) {
                None
            } else if let Some(targets) = self.unread(file, &merged, site) {
                Some(targets)
            } else {
                continue;
            };
            let [Some(base), Some(remover), Some(user)] =
                [BASE, x, y].map(|v| self.module(file, v))
            else {
                return;
            };
            // Else it was broken before the merge, or the use is not new.
            if remover.count(site) > 0 || user.count(site) <= base.count(site) {
                continue;
            }
            match targets {
                None => out.push(self.finding(c, file, site)),
                Some(targets) => pending.push(Pending {
                    candidate: c,
                    file,
                    site: index,
                    targets,
                }),
            }
        }
    }

    /// The finding for `p` now that the files it needs are known, with the paths
    /// of which none may exist: an import it rests on could name them instead.
    /// `texts` is what was read of the repository.
    fn report_pending(
        &self,
        p: &Pending<'_, 's>,
        texts: &BTreeMap<String, Option<String>>,
    ) -> Option<(Finding, BTreeSet<String>)> {
        let c = p.candidate;
        let merged = self.module(p.file, MERGED)?;
        let site = merged.sites.get(p.site)?;
        if self.type_of(p.file, site) != Some((c.home, c.name)) {
            return None;
        }
        let mut others = BTreeSet::new();
        for &(importer, source, home) in self.followed.borrow().iter() {
            let home = self.path(home)?;
            for path in targets(self.path(importer)?, source)? {
                if path == home {
                    continue;
                }
                match texts.get(&path) {
                    _ if self.changed?.contains(path.as_str()) => return None,
                    Some(Some(_)) => return None,
                    Some(None) => {} // No such file.
                    None => {
                        others.insert(path);
                    }
                }
            }
        }
        Some((self.finding(c, p.file, site), others))
    }

    fn finding(&self, c: &Candidate, file: usize, site: &Site) -> Finding {
        Finding {
            path: self.path(file).map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: c.name.to_string(),
            side: Some(c.side),
            message: format!(
                "{} removed `\"{}\"` from `{}`, but {} added `{}`",
                c.side.name(),
                site.value,
                c.name,
                c.side.other().name(),
                site.shown
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    /// The findings, and the most source bytes parsed again at once, with every
    /// syntax tree dropped: 0 means the check read no tree.
    fn run_dropped(files: &[(&str, [&str; 4])]) -> (usize, usize) {
        let files: Vec<FileAnalysis> = files
            .iter()
            .map(|(path, [base, ours, theirs, merged])| {
                let versions = FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged,
                };
                analyze_file(&versions, false).expect("parses")
            })
            .collect();
        let mut out = Vec::new();
        let bytes = reparsed::peak_of(|| run(&files, &[], None, &HashSet::new(), &mut out));
        (out.len(), bytes)
    }

    #[test]
    fn reads_no_tree_without_both_changes() {
        let m = "export type Mode = 'fast' | 'slow';\n";
        let less = "export type Mode = 'fast';\n";
        let more = "export type Mode = 'fast' | 'slow' | 'auto';\n";
        let user = "import { Mode } from './m';\nexport const m: Mode = 'slow';\n";
        let fast = "import { Mode } from './m';\nexport const m: Mode = 'fast';\n";

        let both = "import { Mode } from './m';\nfunction g(m: Mode): Mode {\n  \
                    if (m === 'slow') return 'slow';\n  return m;\n}\n";

        let checked = "import { Mode } from './m';\nclass K {\n  run(m: Mode) {}\n}\n\
                       export const s = 'slow' satisfies Mode;\n\
                       export const g = (k: K) => k.run('slow');\n";

        let bead = [("m.ts", [m, less, m, less]), ("b.ts", ["", "", user, user])];
        let (found, bytes) = run_dropped(&bead);
        assert_eq!(found, 1);
        assert!(bytes > 0, "the counter must see a tree that is read");
        let longest = less.len().max(m.len()).max(user.len());
        assert!(bytes <= longest, "more than one tree at a time: {bytes}");

        let listed = "import { Mode } from './m';\nconst ms: Mode[] = ['slow'];\n\
                      function g(m: Mode) {\n  switch (m) {\n    case 'slow':\n      \
                      return 1;\n  }\n}\n";
        for (name, files) in [
            (
                "no alias change, a case and an array",
                [("m.ts", [m; 4]), ("b.ts", ["", "", listed, listed])],
            ),
            (
                "only an added member, a case and an array",
                [
                    ("m.ts", [m, more, m, more]),
                    ("b.ts", ["", "", listed, listed]),
                ],
            ),
            (
                "no alias change",
                [("m.ts", [m; 4]), ("b.ts", ["", "", user, user])],
            ),
            (
                "no alias change, a return and a comparison",
                [("m.ts", [m; 4]), ("b.ts", ["", "", both, both])],
            ),
            (
                "only an added member, a return and a comparison",
                [("m.ts", [m, more, m, more]), ("b.ts", ["", "", both, both])],
            ),
            (
                "no alias change, a satisfies and a method call",
                [("m.ts", [m; 4]), ("b.ts", ["", "", checked, checked])],
            ),
            (
                "only an added member, a satisfies and a method call",
                [
                    ("m.ts", [m, more, m, more]),
                    ("b.ts", ["", "", checked, checked]),
                ],
            ),
            (
                "only an added member",
                [("m.ts", [m, more, m, more]), ("b.ts", ["", "", user, user])],
            ),
            (
                "no use of the string",
                [("m.ts", [m, less, m, less]), ("b.ts", ["", "", fast, fast])],
            ),
            (
                "one side changed both",
                [("m.ts", [m, less, m, less]), ("b.ts", ["", user, "", user])],
            ),
            (
                "the user is unchanged",
                [("m.ts", [m, less, m, less]), ("b.ts", [user; 4])],
            ),
        ] {
            assert_eq!(run_dropped(&files), (0, 0), "{name}");
        }
    }
}
