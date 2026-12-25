//! A Rust `use` or path of an item the other side moved to another module: one
//! side moves `struct P` from `a.rs` to `c.rs`, the other adds
//! `use crate::a::P;`, calls `crate::a::P::new()`, or uses `P` through
//! `use crate::a::*`. The edits are in different files, so the merge is clean,
//! and the result does not compile (`E0432`, unresolved import, or `E0433` and
//! its like). It is reported as a
//! [`FindingKind::BrokenReference`] ([`super::broken_references`] can't see
//! it: the merge still defines the name).
//!
//! # What counts
//!
//! An item moved when its module (the *home*) defines it once in base and on
//! the other side, no longer defines it on the moving side or in the merge,
//! and another module gained one item of that name and kind. Modules are
//! compared, not files: `a.rs` becoming `a/mod.rs` moves nothing.
//!
//! A use is a `use` whose path starts with `crate`, `self` or `super` and goes
//! through the home to the item, or a path in code or a type that starts with
//! one of them and does (`crate::a::P::new()`, `Vec<super::a::P>`). A path in
//! the arguments of a standard macro that takes plain values
//! ([`VALUE_MACROS`]: `vec![crate::a::P::new()]`) is one in code. All of these
//! may also start at a child module that the same module of the same file
//! declares (`mod a; .. a::P::new()`, `use a::P`). The third form is the bare
//! name in a module with a glob import of the home (`use crate::a::*; ..
//! P::new()`), as a type, the start of a path or a value. In the arguments of a
//! standard macro that is the start of a path (`vec![P::new()]`) or a value
//! that is a whole argument, or is called there (`vec![P]`, `vec![f()]`).
//!
//! A file is reported once, when the other side has more of one form than base
//! and the merge has one. The moving side must have none at all, of any form:
//! otherwise it was broken before the merge, or misread here.
//!
//! # What is left out
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out:
//!
//! - the home may still have the name: a `pub use`, a glob, a macro call or
//!   another item of that name in it, or a new attribute in its file that may
//!   generate items;
//! - a private `use` of the item left in the home, for uses in the home or
//!   below it (others can't see it, so they are reported);
//! - `#[cfg]` on the item, on a module around it or on the use, apart from
//!   `#[cfg(test)]` on the use;
//! - for a path in code, also `#[cfg]` on the `mod b;` that declares its file,
//!   and on or next to a match arm, a field or an argument around it;
//! - a path in an attribute, in `pub(in ..)` or naming a macro;
//! - a path in the arguments of any other macro, of one whose name a
//!   `macro_rules!` of the merge or a `use` of the file binds, or next to an
//!   attribute, a `mod` or a `macro_rules!` in the arguments;
//! - a path in a `mod` inside a function;
//! - a path that starts at `a` without a `mod a` in its module, or in a file
//!   that may bind `a` to something else: a `use`, a glob or a `mod` inside a
//!   function, a type or generic parameter `a`, a macro that mentions it;
//! - `use a::P` below the root of a crate that also has an `a` at its root,
//!   which is what edition 2015 reads;
//! - a bare name or a path from a child module in a standard macro's arguments
//!   that hold an item, and a bare name next to another macro that mentions it;
//! - a bare value in a standard macro's arguments that may bind variables
//!   (`let`, `for`, `=>`, a closure);
//! - a bare name that something else may bring: another glob or a macro call
//!   among the items of its module, a glob inside a function, an item, `use`,
//!   generic parameter or associated type of that name anywhere in the file, a
//!   macro that mentions it, an attribute that may add items, the prelude, a
//!   local, or (for a lowercase type) another crate;
//! - a bare name that is a whole pattern, which binds a variable when the item
//!   is gone, and with it every bare value of that name in the file;
//! - a bare name in a file where the moving side also has the glob and the name;
//! - the home is not shown by exactly one file of the merge, the same as in
//!   base, or an import binds its path or the start of it;
//! - any `#[path]` or `include!`, or a file with a syntax error (one that gives
//!   no tree at all only counts when it names the item or the home);
//! - an item of `lib.rs` or `main.rs`, which are roots of two crates, used in
//!   another file, and one at the top of a file whose module is unknown.
//!
//! Known misses: a path in the arguments of any other macro, one written
//! `crate ::a` with a space, a name through a glob in a standard macro's
//! arguments as `<P>::new()`, `Vec::<P>`, `f::<T>()`, an operand (`1 + P`) or an
//! inline `"{P}"`, a name through a glob inside a function or through a glob of
//! a glob (`use super::*` over `use crate::a::*`), `a::P` where `a` itself comes
//! through `use super::*` or another `use`, `use a::P` below the root when the
//! root also has `a`, a trait whose methods alone need the glob, raw
//! identifiers, items in an inline module inside another one, and a whole
//! module that was renamed or deleted.
//!
//! # Cost
//!
//! Nothing is parsed or walked until the names the analysis already lists show
//! that one side took a name out of one place and added it in another, and a
//! file the other side changed has the name and a `use`, `crate::`, `super::` or
//! `self::`, or a `mod` and a path to the name (`::P`). Then: one walk of each
//! merged file, and of the other versions of files with such a name.

use super::imports::{RustName, Space};
use super::paths_rust::{children, name, scope, segments, text, RustFile};
use super::{mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED};
use super::{OURS, THEIRS};
use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::Node;

const VERSIONS: [usize; 4] = [BASE, OURS, THEIRS, MERGED];

/// The standard macros whose arguments are plain values (the list of
/// [`super::locals_rust`]).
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

/// The types, traits, variants and functions of the standard prelude, in any
/// edition. A name a glob no longer brings may mean one of them.
#[rustfmt::skip]
const PRELUDE: &[&str] = &[
    "AsMut", "AsRef", "AsyncFn", "AsyncFnMut", "AsyncFnOnce", "Box", "Clone", "Copy", "Default",
    "DoubleEndedIterator", "Drop", "Eq", "Err", "ExactSizeIterator", "Extend", "Fn", "FnMut",
    "FnOnce", "From", "FromIterator", "Future", "Into", "IntoFuture", "IntoIterator", "Iterator",
    "None", "Ok", "Option", "Ord", "PartialEq", "PartialOrd", "Result", "Send", "Sized", "Some",
    "String", "Sync", "ToOwned", "ToString", "TryFrom", "TryInto", "Unpin", "Vec", "align_of",
    "align_of_val", "drop", "size_of", "size_of_val",
];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let rust = || files.iter().filter(|f| f.lang.name() == "rust");
    let mut moves = Vec::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let names = maybe_moved(rust, side);
        moves.extend(names.into_iter().map(|n| (side, n)));
    }
    moves.retain(|(_, n)| !opaque.iter().any(|t| mentions(t, n)));
    if moves.is_empty()
        || opaque.iter().any(|t| moves_modules(t))
        || rust().any(|f| f.src.iter().any(|s| moves_modules(s)))
    {
        return;
    }
    let Some(files) = rust().map(RustFile::new).collect::<Option<Vec<_>>>() else {
        return;
    };
    let names: BTreeSet<&str> = moves.iter().map(|(_, n)| *n).collect();
    // `None`: a file can't be parsed again, so what it holds is unknown.
    let Some(merge) = Merge::new(&files, &names) else {
        return;
    };
    for (side, name) in moves {
        merge.report(side, name, opaque, out);
    }
}

/// The names `side` may have moved and the other side may have added a `use`
/// or a path of, by what the analysis already knows.
fn maybe_moved<'f, 'a: 'f, I>(files: impl Fn() -> I, side: MergeSide) -> BTreeSet<&'f str>
where
    I: Iterator<Item = &'f FileAnalysis<'a>>,
{
    let (x, y) = (side.version(), side.other().version());
    let has = |f: &FileAnalysis, v: usize, key: &str| f.defs[v].contains_key(key);
    let changed = || files().filter(|f| f.src[x] != f.src[BASE]);
    let mut names: BTreeSet<&str> = changed()
        .filter(|f| !f.src[MERGED].is_empty())
        .flat_map(|f| {
            let gone = move |k: &&String| has(f, y, k) && !has(f, x, k) && !has(f, MERGED, k);
            f.defs[BASE].keys().filter(gone)
        })
        .filter_map(|key| item_name(key))
        .collect();
    if names.is_empty() {
        return names;
    }
    let gained: BTreeSet<&str> = changed()
        .flat_map(|f| {
            let new = move |k: &&String| !has(f, BASE, k) && has(f, MERGED, k);
            f.defs[x].keys().filter(new)
        })
        .filter_map(|key| item_name(key))
        .collect();
    names.retain(|n| {
        gained.contains(n)
            && files().any(|f| {
                let src = f.src[y];
                let from_child = || src.contains("mod ") && src.contains(&format!("::{n}"));
                src != f.src[BASE]
                    && (["use", "crate::", "super::", "self::"]
                        .iter()
                        .any(|start| src.contains(start))
                        || from_child())
                    && mentions(src, n)
                    && mentions(f.src[MERGED], n)
            })
    });
    names
}

/// The name of the item an entity of a Rust file may be: `P`, or `a.P` and
/// `a.trait P` in an inline module. A type's members (`P.new`) are none.
fn item_name(key: &str) -> Option<&str> {
    let name = match key.split_once('.') {
        None => key,
        Some((owner, _)) if owner.starts_with(char::is_uppercase) => return None,
        Some((_, member)) => member.strip_prefix("trait ").unwrap_or(member),
    };
    let ident = name.chars().all(|c| c.is_alphanumeric() || c == '_');
    (ident && !name.is_empty() && name != "_").then_some(name)
}

/// Whether a module or an item may not be where its file's path says.
fn moves_modules(src: &str) -> bool {
    src.contains("#[path")
        || src.contains("include!")
        || (src.contains("cfg_attr") && src.contains("path ="))
}

// ---------------------------------------------------------------- Modules

/// Where a file sits in its crate, as [`RustFile`] has it.
struct Place<'a> {
    /// The path up to `src`, or the file itself when it is a crate root of
    /// its own (`tests/x.rs`, `src/bin/x.rs`); empty without a path.
    krate: String,
    /// The module path in that crate (`src/a/b.rs` -> `[a, b]`).
    module: Vec<&'a str>,
    /// The file may be any module of its crate, so `crate::` leads nowhere.
    unrooted: bool,
}

/// The crate and module path of the file at `path`.
fn place(path: &str) -> Place<'_> {
    let own_crate = || Place {
        krate: path.to_string(),
        module: Vec::new(),
        unrooted: true,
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
        unrooted: false,
    }
}

/// The `#[cfg(..)]` and `#[cfg_attr(..)]` attributes on `item` and on
/// everything around it, without whitespace.
fn cfgs(item: Node, src: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut next = Some(item);
    while let Some(n) = next {
        let mut above = n.prev_sibling();
        while let Some(a) = above.filter(|a| a.is_extra() || a.kind() == "attribute_item") {
            if a.kind() == "attribute_item" {
                let attr: String = text(a, src)
                    .unwrap_or_default()
                    .split_whitespace()
                    .collect();
                if attr.starts_with("#[cfg") {
                    out.push(attr);
                }
            }
            above = a.prev_sibling();
        }
        next = n.parent();
    }
    out
}

/// Whether a `#[cfg(..)]` stands inside something around `node`, such as a match
/// arm or a list of fields, where [`cfgs`] does not see it. It may be on a
/// neighbour of `node` instead.
fn cfg_inside(node: Node, src: &str) -> bool {
    let is_cfg = |n: &Node| {
        n.kind() == "attribute_item"
            && text(*n, src).is_some_and(|t| {
                let attr: String = t.split_whitespace().collect();
                attr.starts_with("#[cfg")
            })
    };
    let mut next = node.parent();
    while let Some(n) = next {
        // In these an attribute is right before what it is on.
        let plain = matches!(n.kind(), "source_file" | "declaration_list" | "block");
        if !plain && children(n).iter().any(is_cfg) {
            return true;
        }
        next = n.parent();
    }
    false
}

/// Whether the attribute `attr` can't add an item to its module.
fn adds_no_item(attr: &str) -> bool {
    let inner: String = attr.split_whitespace().collect();
    let inner = inner
        .trim_start_matches(['#', '!', '['])
        .trim_end_matches(']');
    let (head, args) = inner.split_once(['(', '=']).unwrap_or((inner, ""));
    match head {
        "allow" | "deny" | "deprecated" | "doc" | "expect" | "forbid" | "ignore" | "inline"
        | "must_use" | "non_exhaustive" | "repr" | "should_panic" | "test" | "warn" => true,
        "derive" => args.trim_end_matches(')').split(',').all(|d| {
            matches!(
                d,
                "" | "Clone"
                    | "Copy"
                    | "Debug"
                    | "Default"
                    | "Eq"
                    | "Hash"
                    | "Ord"
                    | "PartialEq"
                    | "PartialOrd"
            )
        }),
        _ => false,
    }
}

// ---------------------------------------------------------------- Facts

/// An item with one of the moved names.
struct Item<'a> {
    name: &'a str,
    kind: &'static str,
    /// The full path of its module.
    module: Vec<&'a str>,
    cfg: bool,
}

struct Mod<'a> {
    /// Its full path, its own name included.
    path: Vec<&'a str>,
    /// `mod m { .. }`, not `mod m;`.
    inline: bool,
    cfg: bool,
    /// Under a `#[cfg]` other than `#[cfg(test)]`.
    gated: bool,
}

/// A name that a `use` or an `extern crate` binds in a module.
struct Binding<'a> {
    /// The full path of the name.
    path: Vec<&'a str>,
    /// A plain `use`, which only the module and those below it can see.
    private: bool,
}

/// A path in a `use` or in code that has one of the moved names.
struct Use<'a> {
    /// The full path of the module it is written in.
    at: Vec<&'a str>,
    /// The full path it leads to.
    path: Vec<&'a str>,
    /// The child module of `at` that the path starts at.
    head: Option<&'a str>,
    /// Under a `#[cfg]` other than `#[cfg(test)]`, or it may lead elsewhere.
    cfg: bool,
    /// In code or a type, not in a `use`.
    code: bool,
    /// The macros whose arguments it is in.
    macros: Vec<&'a str>,
}

/// A glob import among the items of a module.
struct Glob<'a> {
    /// The full path of its module.
    at: Vec<&'a str>,
    /// The full path of the module it imports, when that is clear.
    path: Option<Vec<&'a str>>,
    /// The child module of `at` that the path starts at.
    head: Option<&'a str>,
    /// Under a `#[cfg]` other than `#[cfg(test)]`, or it may lead elsewhere.
    cfg: bool,
}

/// One of the moved names on its own or as the start of a path.
struct Bare<'a> {
    name: &'a str,
    /// The full path of the module it is written in.
    at: Vec<&'a str>,
    /// A value, not a type or the start of a path.
    value: bool,
    /// Under a `#[cfg]` other than `#[cfg(test)]`, or it may be something else.
    cfg: bool,
    /// The macros whose arguments it is in.
    macros: Vec<&'a str>,
}

/// What one version of a file holds. All paths start at the crate's root.
#[derive(Default)]
struct Facts<'a> {
    items: Vec<Item<'a>>,
    mods: Vec<Mod<'a>>,
    bindings: Vec<Binding<'a>>,
    /// The modules with a glob import or a macro call among their items: they
    /// may hold any name.
    open: Vec<Vec<&'a str>>,
    uses: Vec<Use<'a>>,
    globs: Vec<Glob<'a>>,
    bare: Vec<Bare<'a>>,
    /// A glob import inside a function.
    local_glob: bool,
    /// The moved names the file declares anywhere, or mentions in a macro that
    /// may.
    doubt: BTreeSet<&'a str>,
    /// The moved names that are a whole pattern, which may bind a variable.
    patterns: BTreeSet<&'a str>,
    /// Every name a `use` binds, inside functions too.
    imported: BTreeSet<&'a str>,
    /// The names of the file's `macro_rules!`, and the moved names in them.
    macros: BTreeSet<&'a str>,
    in_macros: BTreeSet<&'a str>,
    /// The names of the modules inside functions, and of lowercase types and
    /// type parameters: they may hide a child module.
    shadows: BTreeSet<&'a str>,
    /// The `macro_rules!` and the calls of macros not in [`VALUE_MACROS`].
    macro_texts: Vec<&'a str>,
    /// How often each attribute that may add items is on an item of a module.
    attrs: BTreeMap<&'a str, usize>,
}

/// The kinds of item a path can lead to, apart from modules.
fn item_kind(kind: &str) -> Option<&'static str> {
    [
        "struct_item",
        "enum_item",
        "union_item",
        "type_item",
        "trait_item",
        "function_item",
        "function_signature_item",
        "const_item",
        "static_item",
    ]
    .into_iter()
    .find(|k| *k == kind)
}

/// The `names` that `text` mentions, as slices of it.
fn mentioned<'n, 'a: 'n>(
    text: &'a str,
    names: &'n BTreeSet<&str>,
) -> impl Iterator<Item = &'a str> + 'n {
    let found = names.iter().filter(move |n| mentions(text, n));
    found.filter_map(move |n| text.get(text.find(n)?..)?.get(..n.len()))
}

/// The name of the macro `call` calls, if it is one of [`VALUE_MACROS`].
fn value_macro<'a>(call: Node, src: &'a str) -> Option<&'a str> {
    let path = segments(text(call.child_by_field_name("macro")?, src)?);
    let name = match path.as_slice() {
        [name] | ["std" | "core" | "alloc", name] => *name,
        _ => return None,
    };
    VALUE_MACROS.contains(&name).then_some(name)
}

/// The arguments of the macro `call`.
fn arguments(call: Node) -> Option<Node> {
    children(call)
        .into_iter()
        .find(|n| n.kind() == "token_tree")
}

/// What the tokens of a macro's arguments hold, at any depth.
#[derive(Default)]
struct Held {
    /// An attribute, a `mod` or a `macro_rules!`.
    unclear: bool,
    /// Any item, which may bind a name.
    item: bool,
    /// Something that may bind a variable.
    binder: bool,
}

impl Held {
    fn new(args: Node, src: &str) -> Self {
        let mut held = Held::default();
        let mut todo = vec![args];
        while let Some(group) = todo.pop() {
            for n in children(group) {
                let token = match n.kind() {
                    "token_tree" => {
                        todo.push(n);
                        continue;
                    }
                    "identifier" => text(n, src).unwrap_or_default(),
                    kind => kind,
                };
                match token {
                    "#" | "mod" | "macro_rules" => held.unclear = true,
                    "use" | "struct" | "enum" | "union" | "type" | "trait" | "fn" | "impl"
                    | "const" | "static" | "extern" => held.item = true,
                    "let" | "|" | "||" | "=>" | "for" => held.binder = true,
                    _ => {}
                }
            }
        }
        held.item |= held.unclear;
        held
    }
}

/// How a name or path in a macro's arguments is written.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    /// It starts with `crate`, `self` or `super`.
    Rooted,
    /// A path that starts at any other name.
    Named,
    /// A name on its own that is a value.
    Value,
    /// The type in `P { .. }`.
    Literal,
}

/// A path in a macro's arguments.
struct MacroPath<'t, 'a> {
    /// Its first token.
    token: Node<'t>,
    path: Vec<&'a str>,
    form: Form,
    /// The macros around it.
    macros: Vec<&'a str>,
}

/// The paths in the arguments `args` of the value macro `outer`, and one of the
/// moved `names` on its own. Those in another kind of macro are left out, and
/// the arguments of each such macro are the second list.
fn macro_paths<'t, 'a>(
    args: Node<'t>,
    outer: &'a str,
    src: &'a str,
    names: &BTreeSet<&str>,
) -> (Vec<MacroPath<'t, 'a>>, Vec<&'a str>) {
    let mut paths = Vec::new();
    let mut others = Vec::new();
    let mut todo = vec![(args, vec![outer])];
    while let Some((group, macros)) = todo.pop() {
        let tokens = children(group);
        let kind = |i: Option<usize>| i.and_then(|i| tokens.get(i)).map_or("", |n| n.kind());
        let mut i = 0;
        while let Some(token) = tokens.get(i).copied() {
            let before = |n: usize| i.checked_sub(n);
            match token.kind() {
                "token_tree" => {
                    let mut macros = macros.clone();
                    let called = before(2)
                        .filter(|_| kind(before(1)) == "!")
                        .filter(|&m| kind(Some(m)) == "identifier");
                    // `!(..)` is a plain value.
                    if let Some(name) = called {
                        let name = tokens.get(name).and_then(|n| text(*n, src));
                        let known = name.filter(|n| VALUE_MACROS.contains(n));
                        let Some(name) = known.filter(|_| kind(before(3)) != "::") else {
                            others.extend(text(token, src));
                            i += 1;
                            continue;
                        };
                        macros.push(name);
                    }
                    todo.push((token, macros));
                }
                first @ ("crate" | "self" | "super" | "identifier")
                    if !matches!(kind(before(1)), "::" | "$" | "." | "'") =>
                {
                    let previous = kind(before(1));
                    let mut path = text(token, src).map(segments).unwrap_or_default();
                    while kind(Some(i + 1)) == "::"
                        && matches!(kind(Some(i + 2)), "identifier" | "super")
                    {
                        i += 2;
                        let seg = tokens.get(i).and_then(|n| text(*n, src));
                        path.extend(seg.into_iter().flat_map(segments));
                    }
                    // The brackets around a group are tokens of it.
                    let whole = matches!(previous, "(" | "[" | "{" | "," | ";" | "&" | "=");
                    let form = match kind(Some(i + 1)) {
                        "!" => None,
                        _ if first != "identifier" => Some(Form::Rooted),
                        "::" => Some(Form::Named),
                        _ if path.len() > 1 => Some(Form::Named),
                        ")" | "]" | "}" | "," | ";" if whole => Some(Form::Value),
                        "token_tree" if whole => {
                            let group = tokens.get(i + 1).and_then(|g| g.child(0));
                            let braces = group.is_some_and(|b| b.kind() == "{");
                            Some(if braces { Form::Literal } else { Form::Value })
                        }
                        _ => None,
                    };
                    let form = form.filter(|_| path.iter().any(|s| names.contains(s)));
                    if let Some(form) = form {
                        paths.push(MacroPath {
                            token,
                            path,
                            form,
                            macros: macros.clone(),
                        });
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }
    (paths, others)
}

/// Whether the identifier `node` is a value, by where it stands. In a pattern
/// only the type of `P(..)` is: a plain `P` there may bind a variable.
fn is_value(node: Node) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    let is = |field| parent.child_by_field_name(field) == Some(node);
    match parent.kind() {
        "arguments" | "array_expression" | "binary_expression" | "return_expression"
        | "tuple_expression" | "unary_expression" => true,
        "block" => children(parent).iter().rev().nth(1) == Some(&node),
        "call_expression" | "generic_function" => is("function"),
        "field_initializer" | "let_condition" | "let_declaration" | "reference_expression" => {
            is("value")
        }
        "tuple_struct_pattern" => is("type"),
        _ => false,
    }
}

/// Whether the identifier `node` is a whole pattern.
fn is_pattern(node: Node) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    let is = |field| parent.child_by_field_name(field) == Some(node);
    match parent.kind() {
        "captured_pattern" | "closure_parameters" | "field_pattern" | "mut_pattern"
        | "or_pattern" | "ref_pattern" | "reference_pattern" | "slice_pattern"
        | "tuple_pattern" => true,
        "match_pattern" => !is("condition"),
        "tuple_struct_pattern" => !is("type"),
        "for_expression" | "let_condition" | "let_declaration" | "parameter" => is("pattern"),
        _ => false,
    }
}

impl<'a> Facts<'a> {
    fn new(
        f: &RustFile<'_, 'a>,
        place: &Place<'a>,
        v: usize,
        names: &BTreeSet<&str>,
    ) -> Option<Self> {
        let mut facts = Facts::default();
        let src = f.src[v];
        let full = |scope: &[&'a str]| [place.module.as_slice(), scope].concat();
        let file_cfg = src.contains("#![cfg");
        let use_cfg = file_cfg && src.replace("#![cfg(test)]", "").contains("#![cfg");
        let gated = |node| use_cfg || cfgs(node, src).iter().any(|c| c != "#[cfg(test)]");
        // The end of the last node whose paths are not code.
        let mut skip = 0;
        walk(&*f.trees[v].get()?, |node| match node.kind() {
            "mod_item" => {
                let name = name(node, "name", src);
                facts.doubt.extend(name.filter(|n| names.contains(n)));
                let (Some(name), Some((mut scope, false))) = (name, scope(node, src)) else {
                    facts.shadows.extend(name);
                    return;
                };
                scope.push(name);
                facts.mods.push(Mod {
                    path: full(&scope),
                    inline: node.child_by_field_name("body").is_some(),
                    cfg: !cfgs(node, src).is_empty(),
                    gated: gated(node),
                });
            }
            "extern_crate_declaration" => {
                let bound = name(node, "alias", src).or_else(|| name(node, "name", src));
                facts.imported.extend(bound);
                if let (Some(name), Some((mut scope, false))) = (bound, scope(node, src)) {
                    scope.push(name);
                    facts.bindings.push(Binding {
                        path: full(&scope),
                        private: false,
                    });
                }
            }
            "use_declaration" => {
                skip = skip.max(node.end_byte());
                if let Some((scope, nested)) = scope(node, src) {
                    let at = full(&scope);
                    facts.add_use(node, src, at, nested, gated(node), place.unrooted, names);
                }
            }
            "scoped_identifier" | "scoped_type_identifier" => {
                // `crate::a::P::new` holds a node for `crate::a::P`.
                if node.start_byte() < skip
                    || !name(node, "name", src).is_some_and(|n| names.contains(n))
                {
                    return;
                }
                let segs = text(node, src).map(segments).unwrap_or_default();
                let Some((scope, _)) = scope(node, src) else {
                    return;
                };
                let at = full(&scope);
                if let Some((head, path)) = lead(&segs, &at, place.unrooted) {
                    facts.uses.push(Use {
                        at,
                        path,
                        head,
                        cfg: gated(node) || cfg_inside(node, src),
                        code: true,
                        macros: Vec::new(),
                    });
                }
            }
            kind @ ("identifier" | "type_identifier" | "shorthand_field_identifier") => {
                let Some(name) = text(node, src).filter(|n| names.contains(n)) else {
                    return;
                };
                let Some(parent) = node.parent().filter(|_| node.start_byte() >= skip) else {
                    return;
                };
                let is = |field| parent.child_by_field_name(field) == Some(node);
                let value = if kind == "type_identifier" {
                    if is("name") && parent.kind() != "struct_expression" {
                        return;
                    }
                    false
                } else if kind == "identifier"
                    && is("path")
                    && matches!(
                        parent.kind(),
                        "scoped_identifier" | "scoped_type_identifier"
                    )
                {
                    false
                } else if kind == "identifier" && is_value(node) {
                    let local = RustName {
                        src,
                        name,
                        pattern_macros: true,
                    };
                    if local.bound(node, Space::Value, |_, _| false) {
                        return;
                    }
                    true
                } else {
                    // The scopes above find a lowercase local.
                    if name.starts_with(char::is_uppercase)
                        && (kind == "shorthand_field_identifier" || is_pattern(node))
                    {
                        facts.patterns.insert(name);
                    }
                    return;
                };
                if let Some((scope, _)) = scope(node, src) {
                    facts.bare.push(Bare {
                        name,
                        at: full(&scope),
                        value,
                        cfg: gated(node) || cfg_inside(node, src),
                        macros: Vec::new(),
                    });
                }
            }
            "type_parameter" | "const_parameter" | "associated_type" => {
                let name = name(node, "name", src);
                facts.shadows.extend(name.filter(|n| !upper(n)));
                facts.doubt.extend(name.filter(|n| names.contains(n)));
            }
            "macro_definition" => {
                facts.macros.extend(name(node, "name", src));
                let text = text(node, src).unwrap_or_default();
                facts.in_macros.extend(mentioned(text, names));
                facts.macro_texts.push(text);
            }
            "visibility_modifier" => skip = skip.max(node.end_byte()),
            "macro_invocation" => {
                // The tokens of the arguments hold no other call.
                skip = skip.max(node.end_byte());
                let call = value_macro(node, src);
                if call.is_none() {
                    facts.macro_texts.extend(text(node, src));
                }
                let mut moved = mentioned(text(node, src).unwrap_or_default(), names).peekable();
                if moved.peek().is_some() {
                    match (call, arguments(node), scope(node, src)) {
                        (Some(call), Some(args), Some((scope, _))) => {
                            let at = full(&scope);
                            let cfg = gated(node) || cfg_inside(node, src);
                            facts.add_macro((call, args), src, &at, cfg, place, names);
                        }
                        (Some(_), ..) => {}
                        (None, ..) => facts.doubt.extend(moved),
                    }
                }
                // `m!();` at the top of a file is an expression.
                let item = node
                    .parent()
                    .filter(|p| p.kind() == "expression_statement")
                    .unwrap_or(node);
                if let Some((scope, false)) = scope(item, src) {
                    facts.open.push(full(&scope));
                }
            }
            "attribute_item" | "inner_attribute_item" => {
                skip = skip.max(node.end_byte());
                if let (Some(attr), Some((_, false))) = (text(node, src), scope(node, src)) {
                    if !adds_no_item(attr) {
                        *facts.attrs.entry(attr).or_default() += 1;
                    }
                }
            }
            kind => {
                let Some(kind) = item_kind(kind) else { return };
                let name = name(node, "name", src);
                let value = matches!(
                    kind,
                    "function_item" | "function_signature_item" | "const_item" | "static_item"
                );
                facts.shadows.extend(name.filter(|n| !value && !upper(n)));
                let Some(name) = name.filter(|n| names.contains(n)) else {
                    return;
                };
                facts.doubt.insert(name);
                // An item of an `extern` block belongs to the module around it.
                let item = node
                    .parent()
                    .and_then(|list| list.parent())
                    .filter(|p| p.kind() == "foreign_mod_item")
                    .unwrap_or(node);
                if let Some((scope, false)) = scope(item, src) {
                    facts.items.push(Item {
                        name,
                        kind,
                        module: full(&scope),
                        cfg: file_cfg || !cfgs(node, src).is_empty(),
                    });
                }
            }
        });
        facts.settle();
        Some(facts)
    }

    /// Keep the paths that start at a child module only where the file declares
    /// that module (a `mod a;` may come after them), and mark those that may
    /// start at something else.
    fn settle(&mut self) {
        let Facts {
            uses,
            globs,
            mods,
            imported,
            local_glob,
            shadows,
            macro_texts,
            ..
        } = self;
        let declared = |at: &[&str], head: &str| {
            let is = |m: &Mod| {
                m.path
                    .split_last()
                    .is_some_and(|(n, up)| *n == head && up == at)
            };
            mods.iter().any(is)
        };
        let unsure = |head: &str| {
            *local_glob
                || imported.contains(head)
                || shadows.contains(head)
                || macro_texts.iter().any(|t| mentions(t, head))
        };
        uses.retain_mut(|u| {
            let Some(head) = u.head else { return true };
            let keep = declared(&u.at, head);
            u.cfg |= keep && unsure(head);
            keep
        });
        for g in globs {
            let Some(head) = g.head else { continue };
            if declared(&g.at, head) {
                g.cfg |= unsure(head);
            } else {
                g.path = None;
            }
        }
    }

    /// Add the paths and bare names in the arguments of the macro `call` (its
    /// name and arguments), which is in module `at`.
    fn add_macro(
        &mut self,
        call: (&'a str, Node),
        src: &'a str,
        at: &[&'a str],
        cfg: bool,
        place: &Place<'a>,
        names: &BTreeSet<&str>,
    ) {
        let (outer, args) = call;
        let (paths, others) = macro_paths(args, outer, src, names);
        if paths.is_empty() {
            return;
        }
        let held = Held::new(args, src);
        for found in paths {
            let MacroPath {
                token,
                path,
                form,
                macros,
            } = found;
            let cfg = cfg
                || match form {
                    Form::Rooted => held.unclear,
                    _ => held.item,
                };
            // A path of one name, or the first of a longer one.
            let first = path.first().copied().filter(|n| names.contains(n));
            if let Some(name) = first.filter(|_| form != Form::Rooted) {
                let local = RustName {
                    src,
                    name,
                    pattern_macros: true,
                };
                let hidden = match form {
                    Form::Value => held.binder || local.bound(token, Space::Value, |_, _| false),
                    Form::Literal => held.binder,
                    Form::Rooted | Form::Named => false,
                };
                if !hidden {
                    self.bare.push(Bare {
                        name,
                        at: at.to_vec(),
                        value: form == Form::Value,
                        cfg: cfg || others.iter().any(|t| mentions(t, name)),
                        macros: macros.clone(),
                    });
                }
            }
            // One use for each node a path in code would have.
            let longer = path.iter().enumerate().skip(1);
            for (i, _) in longer.filter(|(_, s)| names.contains(*s)) {
                if let Some((head, path)) = lead(&path[..=i], at, place.unrooted) {
                    let other = head.is_some_and(|h| others.iter().any(|t| mentions(t, h)));
                    self.uses.push(Use {
                        at: at.to_vec(),
                        path,
                        head,
                        cfg: cfg || other,
                        code: true,
                        macros: macros.clone(),
                    });
                }
            }
        }
    }

    /// Read the `use` item `item` of module `at`; `nested` in a function.
    #[allow(clippy::too_many_arguments)]
    fn add_use(
        &mut self,
        item: Node,
        src: &'a str,
        at: Vec<&'a str>,
        nested: bool,
        cfg: bool,
        unrooted: bool,
        names: &BTreeSet<&str>,
    ) {
        let Some(arg) = item.child_by_field_name("argument") else {
            return;
        };
        let private = !children(item)
            .iter()
            .any(|n| n.kind() == "visibility_modifier");
        let mut todo = vec![(arg, Vec::new())];
        while let Some((node, prefix)) = todo.pop() {
            let joined = |n: Option<Node>| {
                let mut path: Vec<&'a str> = prefix.clone();
                path.extend(n.and_then(|n| text(n, src)).into_iter().flat_map(segments));
                path
            };
            let path = match node.kind() {
                "use_list" => {
                    todo.extend(children(node).into_iter().map(|n| (n, prefix.clone())));
                    continue;
                }
                "scoped_use_list" => {
                    let path = match node.child_by_field_name("path") {
                        Some(path) => joined(Some(path)),
                        None => vec![""], // `use ::{a::b}`: other crates.
                    };
                    todo.extend(node.child_by_field_name("list").map(|l| (l, path)));
                    continue;
                }
                "use_wildcard" => {
                    let path = joined(node.named_child(0));
                    if nested {
                        self.local_glob = true;
                    } else {
                        self.open.push(at.clone());
                        let (head, path) = lead(&path, &at, unrooted).unzip();
                        self.globs.push(Glob {
                            at: at.clone(),
                            path,
                            head: head.flatten(),
                            cfg,
                        });
                    }
                    path
                }
                "identifier" | "scoped_identifier" | "self" | "use_as_clause" => {
                    let mut path = joined(match node.kind() {
                        "use_as_clause" => node.child_by_field_name("path"),
                        _ => Some(node),
                    });
                    if path.last() == Some(&"self") {
                        path.pop(); // `use a::{self}` binds `a`.
                    }
                    let bound = name(node, "alias", src).or(path.last().copied());
                    self.imported.extend(bound);
                    if let (Some(bound), false) = (bound, nested) {
                        self.bindings.push(Binding {
                            path: [at.as_slice(), &[bound]].concat(),
                            private,
                        });
                    }
                    path
                }
                _ => continue,
            };
            if !path.iter().any(|s| names.contains(s)) {
                continue;
            }
            // `use a as b` names the module `a` itself.
            let lead = lead(&path, &at, unrooted).filter(|(h, _)| h.is_none() || path.len() > 1);
            if let Some((head, path)) = lead {
                self.uses.push(Use {
                    at: at.clone(),
                    path,
                    head,
                    cfg,
                    code: false,
                    macros: Vec::new(),
                });
            }
        }
    }
}

/// The full path that `path`, written in module `at`, leads to. `None` for one
/// that may start at another crate or an import.
fn resolve<'a>(path: &[&'a str], at: &[&'a str], unrooted: bool) -> Option<Vec<&'a str>> {
    let (first, rest) = path.split_first()?;
    let mut full = at.to_vec();
    match *first {
        "crate" if unrooted => return None,
        "crate" => full.clear(),
        "self" => {}
        "super" => {
            full.pop()?;
        }
        _ => return None,
    }
    for seg in rest {
        match *seg {
            "super" => {
                full.pop()?;
            }
            seg => full.push(seg),
        }
    }
    Some(full)
}

/// The full path that `path`, written in module `at`, leads to if its first
/// name is a child module of `at`, and that name.
fn child_path<'a>(path: &[&'a str], at: &[&'a str]) -> Option<(&'a str, Vec<&'a str>)> {
    let (head, rest) = path.split_first()?;
    let ident = !head.is_empty() && head.chars().all(|c| c.is_alphanumeric() || c == '_');
    let child = ident
        && !upper(head)
        && !matches!(*head, "crate" | "self" | "super")
        && !rest.contains(&"super");
    child.then(|| (*head, [at, path].concat()))
}

/// The full path that `path`, written in module `at`, leads to, after the child
/// module it starts at, if it does. [`Facts::settle`] checks that module.
#[allow(clippy::type_complexity)]
fn lead<'a>(
    path: &[&'a str],
    at: &[&'a str],
    unrooted: bool,
) -> Option<(Option<&'a str>, Vec<&'a str>)> {
    match resolve(path, at, unrooted) {
        Some(full) => Some((None, full)),
        None => child_path(path, at).map(|(head, full)| (Some(head), full)),
    }
}

fn upper(name: &str) -> bool {
    name.starts_with(char::is_uppercase)
}

// ---------------------------------------------------------------- The check

/// A module by its crate and full path.
type Module<'m, 'a> = (&'m str, &'m [&'a str]);

/// An item that a side moved.
struct Moved<'m, 'a> {
    name: &'m str,
    kind: &'static str,
    /// The file and the module it was in.
    file: usize,
    home: Module<'m, 'a>,
    /// A `use` left in the home binds the name, for the home and those below it.
    bound: bool,
}

/// The Rust files of the merge and what each version of them holds.
struct Merge<'m, 't, 'a> {
    files: &'m [RustFile<'t, 'a>],
    places: Vec<Place<'a>>,
    /// By version, then by file.
    facts: [Vec<Facts<'a>>; 4],
}

impl<'m, 't, 'a> Merge<'m, 't, 'a> {
    /// `None` when a file can't be parsed again.
    fn new(files: &'m [RustFile<'t, 'a>], names: &BTreeSet<&str>) -> Option<Self> {
        let places: Vec<Place> = files
            .iter()
            .map(|f| place(f.path.unwrap_or_default()))
            .collect();
        let mut facts: [Vec<Facts>; 4] = Default::default();
        for (f, place) in files.iter().zip(&places) {
            let named = f.src.iter().any(|s| names.iter().any(|n| s.contains(n)));
            for v in VERSIONS {
                // Every merged file may bind or hold the home.
                let read = !f.src[v].is_empty() && (v == MERGED || named);
                facts[v].push(if read {
                    Facts::new(f, place, v, names)?
                } else {
                    Facts::default()
                });
            }
        }
        // A macro of the merge or an import may hide the standard one.
        let macros: BTreeSet<&str> = facts
            .iter()
            .flatten()
            .flat_map(|f| f.macros.iter().copied())
            .collect();
        for f in facts.iter_mut().flatten() {
            let imported = &f.imported;
            let hidden = |around: &[&str]| {
                let mut around = around.iter();
                around.any(|m| macros.contains(m) || imported.contains(m))
            };
            for u in &mut f.uses {
                u.cfg |= hidden(&u.macros);
            }
            for b in &mut f.bare {
                b.cfg |= hidden(&b.macros);
            }
        }
        // Edition 2015 reads `use a::P` from the root of the crate.
        let mut roots = BTreeSet::new();
        for (place, f) in places.iter().zip(&facts[MERGED]) {
            let paths = f.mods.iter().map(|m| &m.path);
            for path in paths.chain(f.bindings.iter().map(|b| &b.path)) {
                if let [name] = path.as_slice() {
                    roots.insert((place.krate.as_str(), *name));
                }
            }
        }
        for version in &mut facts {
            for (place, f) in places.iter().zip(version) {
                let at_root = |at: &[&str], head: Option<&'a str>| {
                    !at.is_empty() && head.is_some_and(|h| roots.contains(&(&*place.krate, h)))
                };
                for u in f.uses.iter_mut().filter(|u| !u.code) {
                    u.cfg |= at_root(&u.at, u.head);
                }
                for g in &mut f.globs {
                    g.cfg |= at_root(&g.at, g.head);
                }
            }
        }
        Some(Merge {
            files,
            places,
            facts,
        })
    }

    /// Each file of version `v`: its index, its place and what it holds.
    fn version(&self, v: usize) -> impl Iterator<Item = (usize, &Place<'a>, &Facts<'a>)> {
        let files = self.places.iter().zip(&self.facts[v]).enumerate();
        files.map(|(i, (place, facts))| (i, place, facts))
    }

    /// The items called `name` in version `v`, with their files and modules.
    fn items(&self, v: usize, name: &str) -> Vec<(usize, Module<'_, 'a>, &Item<'a>)> {
        self.version(v)
            .flat_map(|(file, place, facts)| {
                let items = facts.items.iter().filter(|i| i.name == name);
                items.map(move |i| (file, (place.krate.as_str(), i.module.as_slice()), i))
            })
            .collect()
    }

    /// Report the uses of `name` that `side` broke by moving it.
    fn report(&self, side: MergeSide, name: &str, opaque: &[&str], out: &mut Vec<Finding>) {
        let (x, y) = (side.version(), side.other().version());
        let items = VERSIONS.map(|v| self.items(v, name));
        // The kind of the only item `name` in `module`.
        let only = |v: usize, module: Module| {
            let mut found = items[v].iter().filter(|(_, m, _)| *m == module);
            let first = found.next().map(|(_, _, i)| i.kind);
            first.filter(|_| found.next().is_none())
        };
        let absent = |v: usize, module: Module| !items[v].iter().any(|(_, m, _)| *m == module);
        for &(file, home, item) in &items[BASE] {
            let kind = Some(item.kind);
            let left = only(BASE, home) == kind
                && only(y, home) == kind
                && absent(x, home)
                && absent(MERGED, home);
            if !left {
                continue;
            }
            let new: Vec<Module> = items[MERGED]
                .iter()
                .map(|(_, m, _)| *m)
                .filter(|m| absent(BASE, *m) && only(x, *m) == kind && only(MERGED, *m) == kind)
                .collect();
            let cfg = items
                .iter()
                .flatten()
                .any(|(_, m, i)| i.cfg && (*m == home || new.contains(m)));
            // A Rust file that can't be read may bind the home's name.
            let unread = home.1.last().is_some_and(|m| {
                let rust = |t: &&&str| t.contains("use ") || t.contains("mod ");
                opaque.iter().filter(rust).any(|t| mentions(t, m))
            });
            if new.is_empty() || cfg || unread || self.unclear(x, file, home, name) {
                continue;
            }
            let moved = Moved {
                name,
                kind: item.kind,
                file,
                home,
                bound: self.bound(x, home, name),
            };
            self.report_uses(side, &moved, out);
        }
    }

    /// Whether module `home` of `file` may still have `name` in version `x` or
    /// in the merge, or its path may lead elsewhere.
    fn unclear(&self, x: usize, file: usize, home: Module, name: &str) -> bool {
        let (krate, path) = home;
        let item = [path, &[name]].concat();
        let kept = [x, MERGED].into_iter().any(|v| {
            self.version(v)
                .filter(|(_, place, _)| place.krate == krate)
                .any(|(_, _, facts)| {
                    facts.open.iter().any(|m| m == path)
                        || facts.mods.iter().any(|m| m.path == item)
                        || facts.bindings.iter().any(|b| !b.private && b.path == item)
                })
        });
        let (Some(f), Some(before), Some(after)) = (
            self.files.get(file),
            self.facts[BASE].get(file),
            self.facts[MERGED].get(file),
        ) else {
            return true;
        };
        let generated = after
            .attrs
            .iter()
            .any(|(attr, n)| before.attrs.get(attr).map_or(true, |b| n > b));
        if kept || generated || f.src.iter().any(|s| s.contains("#![cfg")) {
            return true;
        }

        // The files that hold the home, once for each time they do.
        let mut holders = Vec::new();
        for (i, place, facts) in self.version(MERGED).filter(|(_, p, _)| p.krate == krate) {
            if place.module == path && self.files.get(i).is_some_and(|f| !f.src[MERGED].is_empty())
            {
                holders.push(i);
            }
            for m in facts.mods.iter().filter(|m| path.starts_with(&m.path)) {
                if m.cfg {
                    return true;
                }
                if m.inline && m.path == path {
                    holders.push(i);
                }
            }
            // `mod a; use a::a;` binds a function, not another module `a`.
            let declared = |b: &Binding| facts.mods.iter().any(|m| m.path == b.path);
            if facts
                .bindings
                .iter()
                .any(|b| path.starts_with(&b.path) && !declared(b))
            {
                return true;
            }
        }
        holders != [file]
    }

    /// How often `user` has the bare name of `moved`, in version `v` and in a
    /// module with a glob import of its home. `sure`: only where nothing else
    /// can bring the name.
    fn through_glob(&self, v: usize, user: usize, moved: &Moved, sure: bool) -> usize {
        let Some(facts) = self.facts[v].get(user) else {
            return 0;
        };
        let name = moved.name;
        if sure {
            let in_macro = |(_, _, f): (usize, &Place, &Facts)| f.in_macros.contains(name);
            let attrs = facts.attrs.keys().any(|a| {
                let attr: String = a.split_whitespace().collect();
                attr != "#[cfg(test)]"
            });
            if attrs
                || facts.local_glob
                || facts.doubt.contains(name)
                || facts.imported.contains(name)
                || PRELUDE.contains(&name)
                || self.version(v).any(in_macro)
            {
                return 0;
            }
        }
        let upper = name.starts_with(char::is_uppercase);
        let fits = |b: &&Bare| {
            let kind = match moved.kind {
                "struct_item" => true,
                "enum_item" | "union_item" | "type_item" | "trait_item" => !b.value,
                _ => b.value,
            };
            let clear = !b.cfg
                && (b.value || upper)
                && !(b.value && facts.patterns.contains(name))
                && facts.open.iter().filter(|m| **m == b.at).count() == 1;
            let glob = |g: &Glob| {
                g.at == b.at && g.path.as_deref() == Some(moved.home.1) && !(sure && g.cfg)
            };
            b.name == name && kind && (!sure || clear) && facts.globs.iter().any(glob)
        };
        let bare = facts.bare.iter().filter(fits);
        bare.filter(|b| !(moved.bound && b.at.starts_with(moved.home.1)))
            .count()
    }

    /// Whether `home` still binds `name` with a `use`, in version `x` or in the
    /// merge.
    fn bound(&self, x: usize, home: Module, name: &str) -> bool {
        let (krate, path) = home;
        let item = [path, &[name]].concat();
        [x, MERGED].into_iter().any(|v| {
            self.version(v)
                .filter(|(_, place, _)| place.krate == krate)
                .any(|(_, _, facts)| facts.bindings.iter().any(|b| b.path == item))
        })
    }

    /// Report each file to which the other side added a use of `moved`, which
    /// `side` moved away.
    fn report_uses(&self, side: MergeSide, moved: &Moved, out: &mut Vec<Finding>) {
        let (x, y) = (side.version(), side.other().version());
        let Moved {
            name,
            file,
            home,
            bound,
            ..
        } = *moved;
        let (krate, path) = home;
        let Some(place) = self.places.get(file) else {
            return;
        };
        let item = [path, &[name]].concat();
        // `lib.rs` and `main.rs` are roots of two crates.
        let reaches = |user: usize| {
            let at = self.places.get(user).filter(|at| at.krate == krate);
            at.is_some() && (user == file || !place.module.is_empty())
        };
        // `code`: only the paths in code, or only those in a `use`.
        let uses = |v: usize, user: usize, code: Option<bool>, with_cfg: bool| {
            let Some(facts) = self.facts[v].get(user).filter(|_| reaches(user)) else {
                return 0;
            };
            facts
                .uses
                .iter()
                .filter(|u| u.path.starts_with(&item))
                .filter(|u| code.map_or(true, |c| u.code == c))
                .filter(|u| with_cfg || !u.cfg)
                .filter(|u| !(bound && u.at.starts_with(path)))
                .count()
        };
        let bare = |v: usize, user: usize, sure: bool| {
            let found = reaches(user).then(|| self.through_glob(v, user, moved, sure));
            found.unwrap_or(0)
        };
        if (0..self.files.len())
            .any(|user| uses(x, user, None, true) > 0 || bare(x, user, true) > 0)
        {
            return; // Broken before the merge.
        }
        let home = match (place.unrooted, path) {
            (true, []) => return, // No path to name it by.
            (true, _) => path.join("::"),
            (false, _) => [&["crate"], path].concat().join("::"),
        };
        for (user, f) in self.files.iter().enumerate() {
            let added = |code: bool| {
                let n = |v: usize| uses(v, user, Some(code), false);
                n(MERGED) > 0 && n(y) > n(BASE)
            };
            let added = if added(false) {
                format!("`use {home}::{name}`")
            } else if added(true) && !self.gated(user) {
                format!("`{home}::{name}`")
            } else if bare(MERGED, user, true) > 0
                && bare(y, user, false) > bare(BASE, user, false)
                && !(self.has_glob(x, user, path) && mentions(f.src[x], name))
                && !self.gated(user)
            {
                format!("`{name}` through `use {home}::*`")
            } else {
                continue;
            };
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::BrokenReference,
                symbol: name.to_string(),
                side: Some(side),
                message: format!(
                    "{} moved `{name}` out of `{home}`, but {} added {added}",
                    side.name(),
                    side.other().name(),
                ),
            });
        }
    }

    /// Whether `file` has a glob import of module `home` in version `v`.
    fn has_glob(&self, v: usize, file: usize, home: &[&str]) -> bool {
        let globs = self.facts[v].get(file).into_iter().flat_map(|f| &f.globs);
        globs.into_iter().any(|g| g.path.as_deref() == Some(home))
    }

    /// Whether the merge declares the module of `file`, or one around it, under
    /// a `#[cfg]` other than `#[cfg(test)]`.
    fn gated(&self, file: usize) -> bool {
        let Some(at) = self.places.get(file) else {
            return true;
        };
        self.version(MERGED)
            .filter(|(_, place, _)| place.krate == at.krate)
            .flat_map(|(_, _, facts)| &facts.mods)
            .any(|m| m.gated && at.module.starts_with(&m.path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::{analyze_file, FileVersions};

    const HOME: &str = "pub struct P;\n\npub fn q() {}\n";
    const LEFT: &str = "pub fn q() {}\n";

    /// The findings when theirs changes `src/a.rs` to `left` and `src/c.rs` to
    /// `new`, and ours adds `src/b.rs`, and how many parses they took.
    fn check(left: &str, new: &str, user: &str) -> (usize, usize) {
        let file = |path, base, ours, theirs, merged| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        };
        let c = "pub fn c() {}\n";
        let versions = [
            file("src/a.rs", HOME, HOME, left, left),
            file("src/b.rs", "", user, "", user),
            file("src/c.rs", c, c, new, new),
        ];
        // Without kept trees, every tree the check asks for is a parse.
        let files: Vec<_> = versions
            .iter()
            .map(|f| analyze_file(f, false).expect("parses"))
            .collect();
        let parses = || crate::parse::CACHED_PARSES.with(|n| n.get());
        let before = parses();
        let mut out = Vec::new();
        run(&files, &[], &mut out);
        (out.len(), parses() - before)
    }

    #[test]
    fn it_parses_nothing_unless_a_moved_item_has_a_path() {
        let path = "pub fn z() {\n    let _p = crate::a::P::new();\n}\n";
        let new = "pub fn c() {}\n\npub struct P;\n";
        let same = "pub fn c() {}\n";
        for (what, left, new, user) in [
            ("no move", HOME, same, path),
            ("only removed", LEFT, same, path),
            ("only added", HOME, new, path),
            ("no path", LEFT, new, "pub fn z() {}\n"),
            (
                "another path",
                LEFT,
                new,
                "pub fn z() {\n    crate::a::q();\n}\n",
            ),
            ("the name alone", LEFT, new, "pub struct P;\n"),
            ("a mod and the name", LEFT, new, "mod x;\npub struct P;\n"),
        ] {
            assert_eq!(check(left, new, user), (0, 0), "{what}");
        }
        for user in [
            "pub fn z() {\n    super::a::q();\n}\n",
            "pub fn z() {\n    vec![crate::a::q()];\n}\n",
            "use crate::a::*;\n\npub fn z() {\n    q();\n}\n",
        ] {
            assert_eq!(check(LEFT, new, user), (0, 0), "{user}");
        }
        let (found, parses) = check(LEFT, new, path);
        assert_eq!(found, 1);
        assert!(parses > 0, "the count above would miss a parse");
    }
}
