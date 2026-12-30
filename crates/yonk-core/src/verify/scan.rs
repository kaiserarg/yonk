//! What one source file says about itself: its top-level symbols, the names
//! each one references, and its imports. Language-neutral; the import
//! statements themselves are read by the per-language scanners
//! (`ecma.rs`, `python.rs`, `go.rs`).

use super::support;
use crate::parse::{parse_with_tree, Parsed};
use crate::{EntityKind, Language};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use tree_sitter::Node;

/// The pseudo-symbol for a file's top-level code (statements between
/// entities, import blocks). Every symbol of a file depends on it, because
/// using any symbol loads the module. It can't clash with a real symbol: no
/// supported language allows `<` in an identifier.
pub(crate) const MODULE: &str = "<module>";

/// The pseudo-symbol for the users of a file as a whole (opaque imports,
/// `getattr(module, x)` with no known member); see
/// `Graph::names`. No code of its own, so no change seeds it except a
/// deleted name. It sorts before every identifier (JS `$` included), so
/// node ids keep following hop order (see `explain.rs`).
pub(crate) const NAMES: &str = "#names";

/// One import, export or include as a language scanner reports it. `spec` is
/// the module specifier exactly as written (`./util`, `pkg.mod`,
/// `example.com/m/x`); the language's resolver turns it into files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Import {
    /// `local` is bound to export `name` of `spec`
    /// (`import { name as local }`, `from spec import name as local`).
    Named {
        local: String,
        spec: String,
        name: String,
    },
    /// `local` is bound to the whole module (`import * as local`,
    /// `import spec as local`, a Go package). An empty `local` means "the
    /// target package's own name" (Go imports without an alias).
    Namespace { local: String, spec: String },
    /// Every export of `spec` is visible unqualified (`from spec import *`,
    /// Go dot imports).
    Star { spec: String },
    /// `spec` is loaded and its value used in ways the scanner can't follow
    /// (`require('x')` passed around, dynamic `import('x')`): the whole
    /// file depends on the whole module.
    Opaque { spec: String },
    /// `spec` is loaded for its side effects; nothing is bound.
    SideEffect { spec: String },
    /// `export { name as exported } from spec`.
    ReExport {
        exported: String,
        spec: String,
        name: String,
    },
    /// `export * from spec`.
    ReExportAll { spec: String },
    /// `export { local as exported }`, `export default local`.
    Alias { exported: String, local: String },
    /// Rust `#[path = "path"] mod name;`: the child module `name` lives in
    /// `path`, relative to the declaring file's directory. Binds nothing by
    /// itself (the `mod` is also reported as a [`Import::Named`]); the
    /// resolver reads these to find the module's file.
    ModPath { name: String, path: String },
}

/// A top-level symbol and the identifiers its source mentions. A Python
/// method the scanner split out of its class (see [`ClassInfo`]) is a
/// symbol of its own, named `Class.method`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Symbol {
    pub name: String,
    /// Sorted, deduplicated identifier texts.
    pub refs: Vec<String>,
    /// Sorted, deduplicated string literals shaped like an identifier
    /// (`getattr(obj, "run")`), for languages that look up members by
    /// name ([`LangSupport::string_mentions`](super::LangSupport::string_mentions)).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub strs: Vec<String>,
    /// Sorted, deduplicated names bound by this file's imports that the
    /// symbol uses other than through an attribute, for languages that
    /// tell ([`LangSupport::bare_use`](super::LangSupport::bare_use)):
    /// `getattr(ns, name)`, `f(ns)`, a local rebinding `ns`. A namespace
    /// named here is used opaquely: the symbol depends on all of it, even
    /// if another identifier it mentions matches one of its members.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bare: Vec<String>,
    /// Sorted `Class.name` for each name in [`refs`](Self::refs) the
    /// symbol mentions only as `this.name` in methods of top-level class
    /// `Class` (JS, bead yonk-j2rm): it calls the member of that name of
    /// `Class`, of its bases or of its subclasses, not of any class.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub this_refs: Vec<String>,
    /// Sorted member names in [`this_refs`](Self::this_refs) that depend on
    /// an instance field `this.f.name` of the enclosing class (bead
    /// yonk-gwjg): narrowed only when that enclosing class is itself a
    /// split class with no bases or subclasses in the graph.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub field_refs: Vec<String>,
}

/// A class whose methods are split into symbols of their own
/// (`Class.method`), because nothing but code naming a method can call it:
/// no decorator, no metaclass, no dynamic attribute lookup, and only the
/// bases in `bases` (dotted, as written), which must themselves resolve to
/// such classes in the repo. Methods are matched to their callers by name
/// (see the graph); a class whose bases don't resolve keeps every method
/// part of the class.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ClassInfo {
    pub name: String,
    pub bases: Vec<String>,
    /// The class keeps its methods (it can't be split, or is nested or
    /// unnamed: `name` may then be empty). `bases` lists every base named
    /// by a dotted name: those keep their methods too, since a caller this
    /// class has (an outside base, a decorator) may call theirs.
    #[serde(default)]
    pub whole: bool,
    /// A class that keeps its methods only because it is defined inside a
    /// function (`class CustomContext(click.Context)` in a test), and
    /// otherwise adds no caller of its own: undecorated, no metaclass or
    /// other keyword, no dynamic lookup, every base a plain (dotted) name
    /// the function doesn't rebind, and not rebound or subclassed in its
    /// file. Its bases keep their methods only if one of them doesn't
    /// resolve to a class that may split (bead yonk-999a).
    #[serde(default)]
    pub local: bool,
}

/// Everything the test map needs from one parsed file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FileScan {
    pub symbols: Vec<Symbol>,
    /// Identifiers in top-level code outside any symbol and outside imports.
    pub module_refs: Vec<String>,
    pub imports: Vec<Import>,
    /// The Go package clause's name, or the Java package.
    pub package: Option<String>,
    /// Whether the file declares tests (Rust `#[test]`, JUnit `@Test`).
    #[serde(default)]
    pub tests: bool,
    /// Whether loading the module only imports and defines names (Python:
    /// no top-level calls or patches; see `python.rs`). `false` when the
    /// language doesn't tell.
    #[serde(default)]
    pub defs_only: bool,
    /// Symbols whose definition runs code on import beyond defining a name
    /// (Python: `@app.route(...)`, `JSON = register(...)`; see
    /// `python.rs`): loading the module depends on them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub load_symbols: Vec<String>,
    /// String mentions of top-level code outside any symbol (see
    /// [`Symbol::strs`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub module_strs: Vec<String>,
    /// [`Symbol::bare`] of top-level code outside any symbol.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub module_bare: Vec<String>,
    /// Classes whose methods are symbols of their own (Python).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub classes: Vec<ClassInfo>,
    /// Symbols (or [`MODULE`]) holding a lookup by a computed name that
    /// only forwards a parameter of a function (Python `getattr(obj, attr)`
    /// in `def f(obj, attr)`), possibly through a chain of functions in
    /// this file passing their own parameter on (`def g(o, a): f(o, a)`),
    /// when every call of those functions in this file passes a string
    /// literal. The callers' strings are the mentions. If another file
    /// names one of the [`Forwarder::entries`] other than in calls that
    /// pass literals for its parameter, or a parameter of a chain of its
    /// own whose callers do the same ([`FileScan::imported_calls`]), its
    /// callers are unknown and the symbol mentions every member.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forwarders: Vec<Forwarder>,
    /// Names this file imports (`from m import f`, `from m import f as
    /// g`) or calls as an attribute of an import (`m.f(...)`,
    /// `pkg.m.f(...)`), and uses only as the callee of plain calls: what
    /// those calls pass (Python, TypeScript, JavaScript). See [`ImportedCalls`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub imported_calls: Vec<ImportedCalls>,
    /// Directly exported top-level JavaScript/TypeScript functions proven to
    /// return only string literals written in their bodies, including exports
    /// never called in this file. Private declarations are deliberately absent:
    /// they are not what an importer or a star re-export binds. The graph uses
    /// this file-local evidence to resolve [`DeferredKey`] records in importers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub literal_functions: Vec<String>,
    /// Computed member keys whose calls may be imported literal-returning
    /// functions. Their wildcard is deferred until the graph can resolve the
    /// imports against [`FileScan::literal_functions`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deferred_keys: Vec<DeferredKey>,
    /// Exported names introduced only by TypeScript type re-exports. They do
    /// not bind a runtime value, so deferred literal-key resolution must not
    /// mistake them for value exports (ordinary reference behavior is unchanged).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub type_reexports: Vec<String>,
    /// Module specifiers of `export type * from ...` statements.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub type_reexport_all: Vec<String>,
    /// Modules the test runner loads by name because this file lists them
    /// (Python `pytest_plugins = ["pkg.plugin"]`), as written, sorted and
    /// deduplicated. Loading this file loads them, and their top-level
    /// names (pytest fixtures) are visible to it and to every file that
    /// sees this one's names (see the graph's `link`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plugins: Vec<String>,
}

/// A lookup by a computed name that only forwards what callers pass to
/// the parameters of [`entries`](Self::entries) (see
/// [`FileScan::forwarders`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct Forwarder {
    /// The symbol holding the lookup, or [`MODULE`].
    pub symbol: String,
    /// The functions whose parameter reaches the lookup: the one holding
    /// it first, then the ones calling it with their own parameter, and
    /// so on. Sorted after the first.
    pub entries: Vec<ForwardEntry>,
}

/// Parameter `param` (at positional `index`, `None` when keyword only) of
/// function `name` reaches a forwarded lookup.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct ForwardEntry {
    pub name: String,
    pub index: Option<u32>,
    pub param: String,
}

/// A computed member key containing direct calls of value imports which may
/// resolve to literal-returning functions. `symbol` owns the lookup (or is
/// [`MODULE`]); `callees` are its sorted, deduplicated local import names. If
/// `class` is set, a failed resolution mentions every member of that class's
/// family rather than every split member everywhere.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct DeferredKey {
    pub symbol: String,
    pub callees: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
}

/// Every use of name `name` in a file (imported by name, or called as an
/// attribute of an import) is the callee of a call with no splat, and no
/// string there contains it: the calls' argument positions and keywords
/// given anything but a plain string literal (or `None`) are `computed`
/// and `computed_kw`, over all the calls, except those given a parameter
/// of the caller's own function that only passes it on, which are `via`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ImportedCalls {
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub computed: Vec<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub computed_kw: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub via: Vec<ImportedVia>,
}

/// A call of an [`ImportedCalls::name`] passing, at position `index` or as
/// keyword `kw`, a parameter of its own function: `entries` is the chain
/// of functions in the calling file that parameter comes through, as in
/// [`Forwarder::entries`], whose callers in that file all pass literals
/// (`def h(o, a): return g(o, a)` with `g` imported). Callers in other
/// files are the graph's job, as for a forwarder.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct ImportedVia {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kw: Option<String>,
    pub entries: Vec<ForwardEntry>,
}

impl ImportedCalls {
    /// What these calls pass for `entry`'s parameter: `None` if any call
    /// computes it; otherwise the chains (see [`ImportedVia`]) whose
    /// callers decide it, empty when every call passes a literal (or
    /// leaves it out).
    pub(crate) fn passes(&self, entry: &ForwardEntry) -> Option<Vec<&[ForwardEntry]>> {
        if entry.index.is_some_and(|i| self.computed.contains(&i))
            || self.computed_kw.contains(&entry.param)
        {
            return None;
        }
        Some(
            self.via
                .iter()
                .filter(|v| {
                    (v.index.is_some() && v.index == entry.index)
                        || v.kw.as_deref() == Some(entry.param.as_str())
                })
                .map(|v| v.entries.as_slice())
                .collect(),
        )
    }
}

/// What a language scanner collects while walking a syntax tree.
#[derive(Debug, Default)]
pub(crate) struct ImportScan {
    pub imports: Vec<Import>,
    /// Byte ranges of import statements. Identifiers inside them are names
    /// being bound, not uses, so they are left out of the references.
    pub ranges: Vec<Range<usize>>,
    pub package: Option<String>,
    /// See [`FileScan::tests`].
    pub tests: bool,
    /// See [`FileScan::defs_only`].
    pub defs_only: bool,
    /// See [`FileScan::classes`].
    pub classes: Vec<ClassInfo>,
    /// The method entities (`Class.method`) of [`classes`](Self::classes)
    /// that are symbols of their own.
    pub members: Vec<String>,
    /// Start bytes of code that looks up members by a computed name
    /// (`getattr(obj, name)`): the symbol there mentions every member (see
    /// [`ANY_MEMBER`]).
    pub dynamic_at: Vec<usize>,
    /// Start bytes of code that looks members of its own class up by a
    /// computed name (JS `this[key()]` in a method of `class`): `(class,
    /// start byte)`. The symbol there mentions every member of the class
    /// and of its subclasses ([`ANY_MEMBER`] followed by the class name).
    pub class_dynamic_at: Vec<(String, usize)>,
    /// Start bytes of the `name` of `this.name` in a method of a top-level
    /// class, with that class: `(class, start byte)`. See
    /// [`Symbol::this_refs`].
    pub this_members: Vec<(String, usize)>,
    /// Subset of [`this_members`](Self::this_members) byte offsets that came
    /// from `this.f.name` in an enclosing class's method (bead yonk-gwjg).
    /// See [`Symbol::field_refs`].
    pub this_field_sites: Vec<usize>,
    /// Start bytes of top-level statements that run code on import (see
    /// [`FileScan::load_symbols`]).
    pub load_at: Vec<usize>,
    /// Lookups by a parameter of a function every call in this file
    /// passes a string literal for: `(entries, start byte)`. See
    /// [`FileScan::forwarders`].
    pub forwarded: Vec<(Vec<ForwardEntry>, usize)>,
    /// See [`FileScan::imported_calls`].
    pub imported_calls: Vec<ImportedCalls>,
    /// See [`FileScan::literal_functions`].
    pub literal_functions: Vec<String>,
    /// Deferred computed keys as `(start byte, local callees, own class)`.
    /// [`scan_parsed`] replaces the byte offset with its owning symbol.
    pub deferred_keys: Vec<(usize, Vec<String>, Option<String>)>,
    /// See [`FileScan::type_reexports`].
    pub type_reexports: Vec<String>,
    /// See [`FileScan::type_reexport_all`].
    pub type_reexport_all: Vec<String>,
    /// See [`FileScan::plugins`].
    pub plugins: Vec<String>,
}

/// The mention, in [`Symbol::strs`], of every split-out class member: its
/// symbol looks members up by a computed name. Not an identifier, so it
/// can't clash with a real string mention. Followed by a class name
/// (`*Duration`), it mentions every member of that class of the same file
/// and of its subclasses (see [`ImportScan::class_dynamic_at`]).
pub(crate) const ANY_MEMBER: &str = "*";

/// The top-level symbol an entity name belongs to: class members
/// (`Class.method`, `Class.get x`) and Go methods (`Type.Method`) belong to
/// their class or type, and duplicate suffixes (`f#2`) are dropped.
/// Interstitials and import blocks belong to [`MODULE`].
pub(crate) fn top_symbol(kind: Option<EntityKind>, name: &str) -> &str {
    if matches!(kind, Some(EntityKind::Interstitial | EntityKind::Import))
        || (kind.is_none() && (name.contains('|') || name == "import"))
    {
        return MODULE;
    }
    let end = name.find(['.', '#', ' ']).unwrap_or(name.len());
    &name[..end]
}

/// Scan `src` as `lang`. Returns `None` if the file does not parse cleanly:
/// its symbols can't be trusted, so callers treat it as one opaque unit.
pub(crate) fn scan_file(lang: Language, src: &str) -> Option<FileScan> {
    if let Ok(parsed) = parse_with_tree(lang, src) {
        return scan_parsed(lang, src, &parsed);
    }
    let src = mask_variance(lang, src)?;
    scan_parsed(lang, &src, &parse_with_tree(lang, &src).ok()?)
}

/// `src` with the variance annotations of TypeScript 4.7 (`<in out T>`) blanked
/// out, which the grammar lacks: same length, same lines, same names. `None`
/// if there is none. Only the test map reads a file this way, and only one
/// that did not parse as written.
fn mask_variance(lang: Language, src: &str) -> Option<String> {
    if !matches!(lang, Language::TypeScript | Language::Tsx) {
        return None;
    }
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    // Words and single punctuation characters, with their byte offsets.
    let mut tokens: Vec<(usize, &str)> = Vec::new();
    let mut chars = src.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        if c.is_whitespace() {
            continue;
        }
        let mut end = start + c.len_utf8();
        if word(c) {
            while let Some((at, c)) = chars.next_if(|&(_, c)| word(c)) {
                end = at + c.len_utf8();
            }
        }
        tokens.push((start, &src[start..end]));
    }
    let token = |i: usize| tokens.get(i).map_or("", |t| t.1);
    let is_word = |i: usize| token(i).starts_with(word);
    let mut out = src.as_bytes().to_vec();
    let mut masked = false;
    for (i, &(_, open)) in tokens.iter().enumerate() {
        if open != "<" && open != "," {
            continue;
        }
        let first = i + 1 + usize::from(token(i + 1) == "const");
        let mut name = first;
        while matches!(token(name), "in" | "out")
            && is_word(name + 1)
            && token(name + 1) != "extends"
        {
            name += 1;
        }
        if name > first && is_word(name) && matches!(token(name + 1), ">" | "," | "=" | "extends") {
            for &(at, modifier) in &tokens[first..name] {
                out[at..at + modifier.len()].fill(b' ');
            }
            masked = true;
        }
    }
    masked.then(|| String::from_utf8(out).ok()).flatten()
}

/// [`scan_file`] on a version already parsed by [`parse_with_tree`], so a
/// caller that also needs its entities parses it once (bead yonk-io9j).
pub(crate) fn scan_parsed(lang: Language, src: &str, parsed: &Parsed) -> Option<FileScan> {
    let lang_support = support(lang)?;
    let Parsed { entities, tree } = parsed;
    let mut imports = ImportScan::default();
    lang_support.scan_imports(tree.root_node(), src, &mut imports);
    imports.ranges.sort_by_key(|r| r.start);

    imports.members.sort_unstable();
    let strings = lang_support.string_mentions();

    // Owner of each byte range: a top-level symbol, a split-out member, or
    // None for module code.
    let owners: Vec<(usize, Option<&str>)> = entities
        .iter()
        .map(|e| {
            let member = e.name.split('#').next().unwrap_or(&e.name);
            let sym = match imports.members.binary_search_by(|m| m.as_str().cmp(member)) {
                Ok(i) if e.kind == EntityKind::Method => imports.members[i].as_str(),
                _ => lang_support.symbol(Some(e.kind), &e.name),
            };
            (e.span.start, (sym != MODULE).then_some(sym))
        })
        .collect();

    let mut refs: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut strs: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut module_refs: BTreeSet<&str> = BTreeSet::new();
    let mut module_strs: BTreeSet<&str> = BTreeSet::new();
    // Names the imports bind: only their bare uses matter (see `Symbol::bare`).
    let bound: BTreeSet<&str> = imports
        .imports
        .iter()
        .filter_map(|imp| match imp {
            Import::Named { local, .. } | Import::Namespace { local, .. } => Some(local.as_str()),
            _ => None,
        })
        .filter(|l| !l.is_empty())
        .collect();
    let mut bare: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut module_bare: BTreeSet<&str> = BTreeSet::new();
    // `this.name` mentions (see `Symbol::this_refs`): symbol -> name ->
    // classes, and the names each symbol also mentions any other way.
    imports.this_members.sort_unstable_by_key(|(_, at)| *at);
    imports.this_field_sites.sort_unstable();
    let mut this_refs: BTreeMap<&str, BTreeMap<&str, BTreeSet<&str>>> = BTreeMap::new();
    let mut field_refs: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut other_refs: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (_, owner) in &owners {
        if let Some(sym) = owner {
            refs.entry(sym).or_default();
        }
    }
    let owner_at = |at: usize| {
        let idx = owners.partition_point(|(start, _)| *start <= at);
        idx.checked_sub(1).and_then(|i| owners[i].1)
    };
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if in_ranges(&imports.ranges, node.start_byte(), node.end_byte()) {
            continue;
        }
        if strings && matches!(node.kind(), "string_content" | "string_fragment") {
            let set = match owner_at(node.start_byte()) {
                Some(sym) => strs.entry(sym).or_default(),
                None => &mut module_strs,
            };
            set.extend(string_names(&src[node.byte_range()]));
            continue;
        }
        if node.child_count() == 0 {
            if node.is_named() && node.kind().contains("identifier") {
                let name = &src[node.byte_range()];
                // Go's blank identifier `_` binds and names nothing: every
                // `var _ I = &T{}` assertion shares the symbol `_`, and a
                // `for _, x := range` must not make a function depend on
                // all of them (bead yonk-69np).
                if lang_support.is_blank(name) {
                    continue;
                }
                let owner = owner_at(node.start_byte());
                match owner {
                    Some(sym) => {
                        refs.entry(sym).or_default().insert(name);
                        if !imports.this_members.is_empty() {
                            let at = node.start_byte();
                            let start = imports.this_members.partition_point(|(_, a)| *a < at);
                            if imports
                                .this_members
                                .get(start)
                                .is_some_and(|(_, a)| *a == at)
                            {
                                let classes =
                                    this_refs.entry(sym).or_default().entry(name).or_default();
                                for (class, _) in imports.this_members[start..]
                                    .iter()
                                    .take_while(|(_, a)| *a == at)
                                {
                                    classes.insert(class.as_str());
                                }
                                if imports.this_field_sites.binary_search(&at).is_ok() {
                                    field_refs.entry(sym).or_default().insert(name);
                                }
                            } else {
                                other_refs.entry(sym).or_default().insert(name);
                            }
                        }
                    }
                    None => {
                        module_refs.insert(name);
                    }
                }
                if !bound.contains(name) {
                    continue;
                }
                // `getattr(ns, "Kind")` is `ns.Kind`: name the member.
                if let Some(member) = lang_support.literal_member(node, src) {
                    match owner {
                        Some(sym) => refs.entry(sym).or_default().insert(member),
                        None => module_refs.insert(member),
                    };
                } else if lang_support.bare_use(node) {
                    match owner {
                        Some(sym) => bare.entry(sym).or_default().insert(name),
                        None => module_bare.insert(name),
                    };
                }
            }
            continue;
        }
        push_children(node, &mut stack);
    }
    for &at in &imports.dynamic_at {
        let set = match owner_at(at) {
            Some(sym) => strs.entry(sym).or_default(),
            None => &mut module_strs,
        };
        set.insert(ANY_MEMBER);
    }
    let class_any: Vec<(String, usize)> = imports
        .class_dynamic_at
        .iter()
        .map(|(class, at)| (format!("{ANY_MEMBER}{class}"), *at))
        .collect();
    for (mention, at) in &class_any {
        let set = match owner_at(*at) {
            Some(sym) => strs.entry(sym).or_default(),
            None => &mut module_strs,
        };
        set.insert(mention.as_str());
    }

    let mut load_symbols: Vec<String> = imports
        .load_at
        .iter()
        .filter_map(|&at| owner_at(at))
        .map(str::to_string)
        .collect();
    load_symbols.sort_unstable();
    load_symbols.dedup();

    let mut forwarders: Vec<Forwarder> = std::mem::take(&mut imports.forwarded)
        .into_iter()
        .map(|(entries, at)| Forwarder {
            symbol: owner_at(at).unwrap_or(MODULE).to_string(),
            entries,
        })
        .collect();
    forwarders.sort_unstable();
    forwarders.dedup();

    let mut literal_functions = imports.literal_functions;
    literal_functions.sort_unstable();
    literal_functions.dedup();
    let mut deferred_keys: Vec<DeferredKey> = std::mem::take(&mut imports.deferred_keys)
        .into_iter()
        .map(|(at, callees, class)| DeferredKey {
            symbol: owner_at(at).unwrap_or(MODULE).to_string(),
            callees,
            class,
        })
        .collect();
    deferred_keys.sort_unstable();
    deferred_keys.dedup();
    let mut type_reexports = imports.type_reexports;
    type_reexports.sort_unstable();
    type_reexports.dedup();
    let mut type_reexport_all = imports.type_reexport_all;
    type_reexport_all.sort_unstable();
    type_reexport_all.dedup();

    Some(FileScan {
        forwarders,
        imported_calls: imports.imported_calls,
        literal_functions,
        deferred_keys,
        type_reexports,
        type_reexport_all,
        plugins: imports.plugins,
        symbols: refs
            .into_iter()
            .map(|(name, refs)| Symbol {
                name: name.to_string(),
                refs: refs.into_iter().map(str::to_string).collect(),
                strs: strs
                    .remove(name)
                    .into_iter()
                    .flatten()
                    .map(str::to_string)
                    .collect(),
                bare: bare
                    .remove(name)
                    .into_iter()
                    .flatten()
                    .map(str::to_string)
                    .collect(),
                this_refs: {
                    let other = other_refs.get(name);
                    this_refs
                        .remove(name)
                        .into_iter()
                        .flatten()
                        .filter(|(m, _)| !other.is_some_and(|o| o.contains(m)))
                        .flat_map(|(m, classes)| {
                            classes.into_iter().map(move |class| format!("{class}.{m}"))
                        })
                        .collect::<BTreeSet<String>>()
                        .into_iter()
                        .collect()
                },
                field_refs: {
                    let other = other_refs.remove(name).unwrap_or_default();
                    field_refs
                        .remove(name)
                        .into_iter()
                        .flatten()
                        .filter(|m| !other.contains(m))
                        .map(str::to_string)
                        .collect()
                },
            })
            .collect(),
        module_refs: module_refs.into_iter().map(str::to_string).collect(),
        module_strs: module_strs.into_iter().map(str::to_string).collect(),
        module_bare: module_bare.into_iter().map(str::to_string).collect(),
        classes: imports.classes,
        imports: imports.imports,
        package: imports.package,
        tests: imports.tests,
        defs_only: imports.defs_only,
        load_symbols,
    })
}

/// The names a string literal's text may name members by: the whole text
/// if it is an identifier (`getattr(o, "run")`), each part of a dotted
/// path without spaces (`attrgetter("item.label")`), and the names in
/// format fields (`"{0.label}"`, `"{obj.name!r}"`).
fn string_names(s: &str) -> Vec<&str> {
    if !s.contains(char::is_whitespace) {
        return idents(s);
    }
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            break;
        };
        // `{obj.name!r:>10}`: the field, without conversion and spec.
        let field = &after[..close];
        let field = &field[..field.find(['!', ':']).unwrap_or(field.len())];
        out.extend(idents(field));
        rest = &after[close + 1..];
    }
    out
}

/// The identifier-shaped words of `t`.
fn idents(t: &str) -> Vec<&str> {
    t.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| is_identifier(w))
        .collect()
}

/// Whether `s` is shaped like an identifier (`run`, `_private`).
pub(super) fn is_identifier(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || c == '_')
}

fn push_children<'t>(node: Node<'t>, stack: &mut Vec<Node<'t>>) {
    let mut cursor = node.walk();
    stack.extend(node.children(&mut cursor));
}

/// Whether `start..end` lies inside one of the sorted `ranges`.
fn in_ranges(ranges: &[Range<usize>], start: usize, end: usize) -> bool {
    let idx = ranges.partition_point(|r| r.start <= start);
    idx.checked_sub(1)
        .is_some_and(|i| ranges[i].start <= start && end <= ranges[i].end)
}

/// The text of a string literal node without its quotes.
pub(crate) fn unquote(s: &str) -> String {
    let s = s.trim();
    let s = s.strip_prefix(['"', '\'', '`']).unwrap_or(s);
    let s = s.strip_suffix(['"', '\'', '`']).unwrap_or(s);
    s.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_variance_annotations_are_blanked() {
        let cases = [
            ("class A<in T> {}", Some("class A<   T> {}")),
            ("class A<in out T> {}", Some("class A<       T> {}")),
            (
                "type F<const out K, in V = 1> = K",
                Some("type F<const     K,    V = 1> = K"),
            ),
            (
                "interface I<\n  in out T extends U,\n> {}",
                Some("interface I<\n         T extends U,\n> {}"),
            ),
            ("class A<in out> {}", Some("class A<   out> {}")),
            // `out` as a name, and `in` as an operator.
            ("class A<out> {}", None),
            ("class A<out extends string> {}", None),
            ("f(a, out, b); if (k < n) for (k in o) {}", None),
        ];
        for (src, masked) in cases {
            let got = mask_variance(Language::TypeScript, src);
            assert_eq!(got.as_deref(), masked, "{src}");
        }
        assert_eq!(
            mask_variance(Language::JavaScript, "class A<in T> {}"),
            None
        );
    }
}
