//! Part of check 1, [`FindingKind::BrokenReference`]: one side removes a key
//! from a module-level Python dict, the other adds a read of it
//! (`CFG["port"]`). Git merges this cleanly, but the read raises a `KeyError`
//! (bead yonk-mzdqv). `keys_ecma` does the same for constant objects.
//!
//! # What counts
//!
//! The dict is a top-level `CFG = {..}`, with or without an annotation, that
//! is the only binding of the name in its file, the *home*. The key is a plain
//! string that is in the dict in base and on the reading side, and neither on
//! the removing side nor in the merge. The read is in the home or in another
//! Python file of the merge with one top-level `from M import CFG`, where only
//! the home can be `M`. A read through the module, `m.CFG["port"]`, counts too
//! when a top-level `import m`, `import M as m`, `from p import m` or
//! `from p import M as m` is the file's only binding of `m`. It is reported when
//! the removing side reads the key nowhere, and the reading side and the merge
//! read it more often than base.
//!
//! A key of a dict literal that is itself a value in the dict counts too
//! (bead yonk-1lp83.374), read with two plain string keys: `CFG["d"]["x"]`. The
//! inner dict must be a literal under `"d"` in all four versions, by the same
//! rules for its keys, and `"d"` must be in the outer dict once. If `"d"` itself
//! was removed, that is the one finding.
//!
//! The finding can reject a clean entity merge, so [`uses`] knows the few uses
//! that leave a dict as it is, and any other use of the name, in any file of
//! the merge and in any version, drops the key:
//!
//! - a dict that is written to, updated, passed on, returned or given another
//!   name, or that has a `**` entry or a key that is not a plain literal;
//! - a parameter, a local or a second assignment of the same name in the home
//!   or in a file that imports it, an import with an alias, a star import;
//! - for a key of an inner dict, any use that writes to that dict or may hand it
//!   out: `d = CFG["d"]`, `CFG[k]`, `CFG.get("d")`, `CFG.values()`;
//! - the name as a string (`patch.dict("a.CFG")`), but for `__all__`, and a
//!   file that names the dict and mentions `globals`, `setattr` or the like;
//! - a file that names the dict and has a syntax error or a conflict.
//!
//! A package can hold something else than its module `m` under that name. So
//! `from p import m` and `import p.m as n` count for nothing, and may be a read
//! of the key, in a file that assigns to a `.m` (`from p import m` only), or
//! when the merge has a `p.py`, or a `p/__init__.py` that names `m`, has a star
//! import, a `__getattr__` or the like, or can't be read ([`package_keeps`]).
//! A file that can't be read comes without its path, so any that may be Python
//! is taken for that `__init__.py`.
//!
//! A read is left out if it may be there to fail or never run: in a `try`, a
//! lambda or a `with` that expects an exception, or in a file that tests
//! `in CFG` or calls `CFG.get` with this key or an unknown one. For a key of an
//! inner dict, the same tests of `CFG["d"]` count, and `in CFG` as well.
//!
//! # Limits
//!
//! Not seen: files the merge did not change, a read through a file that exports
//! the dict again or through another variable, `import a` or `from a import CFG`
//! in another directory than `a.py`, and a key whose text is still a key
//! anywhere in the dict, at any depth. Nor is a key of a dict two or more levels
//! down (`CFG["a"]["b"]["x"]`), or of an inner dict that a side replaced by
//! something else than a literal, or a read of one that is not two plain keys
//! (`d = CFG["d"]`, `CFG["d"].get("x")`). Nor is a read through a module
//! that is imported as `import p.m` (`p.m.CFG["port"]`), or inside a function,
//! an `if` or a `try`, or that the file also uses by itself (`f(m)`).
//!
//! A `p/__init__.py` that the merge did not change is not read: a read is
//! reported even if that file binds `m` to something else, or if another file
//! than the reader assigns to `p.m`. One in the merge that merely names `m`
//! (`from . import m`, `__all__`) hides the read.
//!
//! # Cost
//!
//! No tree is read, and so none is parsed again, until the text of a dict lost
//! a key and the text of a file the other side changed has both the dict's
//! name and the key.

use super::arity::py_module_paths;
use super::{count, mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED};
use crate::{Entity, EntityKind, Language};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use tree_sitter::{Node, Tree};

/// Names that may bind or change a variable of a module unseen.
const DYNAMIC: &[&str] = &[
    "globals",
    "locals",
    "vars",
    "setattr",
    "__setattr__",
    "__dict__",
    "exec",
    "eval",
    "reload",
];

/// Names besides [`DYNAMIC`] by which a package may give out another module.
const LAZY: &[&str] = &["__getattr__", "__path__", "modules"];

/// A dict's name and one of its keys.
type Key<'a> = (&'a str, &'a str);

/// The string keys of a dict, each with those of the dict literal it holds.
/// That is `None` for any other value, for a literal whose keys can't all be
/// read, and for a key that is there twice.
type Keys<'a> = HashMap<&'a str, Option<HashSet<&'a str>>>;

/// The key whose uses are looked for.
#[derive(Clone, Copy)]
struct Target<'k> {
    /// The name of the dict.
    name: &'k str,
    /// The `d` of `CFG["d"]["x"]`; `None` for a key of the dict itself.
    outer: Option<&'k str>,
    /// The key.
    text: &'k str,
}

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    for home in files.iter().filter(|f| is_module(f)) {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let (x, y) = (side.version(), side.other().version());
            for key in lost_candidates(&home.src, &home.entities, &home.defs, x, y) {
                check_key(files, opaque, home, side, key, out);
            }
        }
    }
}

/// Whether `f` is Python code, not a stub.
fn is_module(f: &FileAnalysis) -> bool {
    f.lang == Language::Python && f.path.map_or(true, |p| p.ends_with(".py"))
}

/// The keys that version `x` seems to have removed from a constant of the file
/// while `y` kept them, when the merge has `x`'s change. It gets no tree, so
/// that a merge without such a change costs nothing more.
fn lost_candidates<'a>(
    src: &[&'a str; 4],
    entities: &'a [Cow<[Entity]>; 4],
    defs: &[HashMap<String, usize>; 4],
    x: usize,
    y: usize,
) -> Vec<Key<'a>> {
    if src[x] == src[BASE] || src[MERGED] == src[y] {
        return Vec::new();
    }
    let constants = |v: usize| -> HashMap<&'a str, &'a str> {
        entities[v]
            .iter()
            .filter(|e| e.kind == EntityKind::Constant && !e.name.contains(['.', '/', '#']))
            .filter_map(|e| Some((e.name.as_str(), src[v].get(e.span.clone())?)))
            .collect()
    };
    let [base, new, kept, merged] = [BASE, x, y, MERGED].map(constants);
    let mut out = Vec::new();
    for (&name, &before) in &base {
        let texts = (new.get(name), kept.get(name), merged.get(name));
        let (Some(&new), Some(&kept), Some(&merged)) = texts else {
            continue;
        };
        if new == before || merged == kept || (0..4).any(|v| count(&defs[v], name) != 1) {
            continue;
        }
        let [new, kept, merged] = [new, kept, merged].map(quoted_keys);
        out.extend(
            quoted_keys(before)
                .into_iter()
                .filter(|k| kept.contains(k) && !new.contains(k) && !merged.contains(k))
                .map(|k| (name, k)),
        );
    }
    out.sort_unstable();
    out
}

/// Every text between two equal quotes of one line that a `:` follows. Each
/// quote is tried as the first one, so that an apostrophe hides no key; the
/// trees tell later which ones are keys. Lines that are only a comment are
/// left out, as that is a way to remove a key.
fn quoted_keys(text: &str) -> HashSet<&str> {
    let mut keys = HashSet::new();
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        let offset = start;
        start += line.len();
        if line.trim_start().starts_with('#') {
            continue;
        }
        for (at, quote) in line.match_indices(['"', '\'']) {
            let Some(rest) = line.get(at + 1..) else {
                continue;
            };
            let Some(len) = rest.find(quote) else {
                continue;
            };
            // The `:` may be on a later line.
            let after = text.get(offset + at + len + 2..).unwrap_or_default();
            if after.trim_start().starts_with(':') {
                keys.extend(rest.get(..len));
            }
        }
    }
    keys
}

/// Report the reads of a key that `side` seems to have removed, from the dict
/// itself or from a dict literal in it.
fn check_key<'a>(
    files: &[FileAnalysis<'a>],
    opaque: &[&str],
    home: &FileAnalysis<'a>,
    side: MergeSide,
    key: Key,
    out: &mut Vec<Finding>,
) {
    let (name, text) = key;
    let (x, y) = (side.version(), side.other().version());
    let has_both = |src: &str| src.contains(text) && mentions(src, name);
    let read = files.iter().any(|f| {
        is_module(f) && f.src[y] != f.src[BASE] && has_both(f.src[y]) && has_both(f.src[MERGED])
    });
    if !read || opaque.iter().any(|o| mentions(o, name)) {
        return;
    }
    let Some(base) = dict_keys(home, BASE, name) else {
        return;
    };
    let inner_has = |keys: &HashSet<&str>| keys.contains(text);
    let mut outers: Vec<&str> = base
        .iter()
        .filter(|(_, inner)| inner.as_ref().is_some_and(inner_has))
        .map(|(&outer, _)| outer)
        .collect();
    if outers.is_empty() && !base.contains_key(text) {
        return;
    }
    outers.sort_unstable();
    let Some(kept) = dict_keys(home, y, name) else {
        return;
    };
    let Some(new) = dict_keys(home, x, name) else {
        return;
    };
    let Some(merged) = dict_keys(home, MERGED, name) else {
        return;
    };
    let has = [&base, &kept, &new, &merged].map(|keys| keys.contains_key(text));
    if has == [true, true, false, false] {
        let outer = None;
        report(files, opaque, home, side, Target { name, outer, text }, out);
    }
    for outer in outers {
        let has = [&kept, &new, &merged].map(|keys| keys.get(outer)?.as_ref().map(inner_has));
        if has == [Some(true), Some(false), Some(false)] {
            let outer = Some(outer);
            report(files, opaque, home, side, Target { name, outer, text }, out);
        }
    }
}

/// Report the files where the merge kept a read of the key that the other side
/// than `side`, which removed it, added.
fn report<'a>(
    files: &[FileAnalysis<'a>],
    opaque: &[&str],
    home: &FileAnalysis<'a>,
    side: MergeSide,
    target: Target,
    out: &mut Vec<Finding>,
) {
    let (x, y) = (side.version(), side.other().version());
    let read = |v: usize| uses(files, opaque, home, v, target);
    let Some(removed) = read(x) else {
        return;
    };
    if removed.other || removed.reads.iter().any(|&n| n > 0) {
        return;
    }
    let (Some(base), Some(new), Some(merged)) = (read(BASE), read(y), read(MERGED)) else {
        return;
    };
    let counts = base.reads.iter().zip(&new.reads).zip(&merged.reads);
    let quoted = |key: &str| {
        let quote = if key.contains('"') { '\'' } else { '"' };
        format!("{quote}{key}{quote}")
    };
    let key = quoted(target.text);
    let dict = match target.outer {
        Some(outer) => format!("{}[{}]", target.name, quoted(outer)),
        None => target.name.to_string(),
    };
    for (f, ((base, new), merged)) in files.iter().zip(counts) {
        if new <= base || merged <= base {
            continue;
        }
        out.push(Finding {
            path: f.path.map(str::to_string),
            kind: FindingKind::BrokenReference,
            symbol: target.text.to_string(),
            side: Some(side),
            message: format!(
                "{} removed `{key}` from `{dict}`, but {} added `{dict}[{key}]`.",
                side.name(),
                side.other().name(),
            ),
        });
    }
}

/// The keys of the one top-level dict `name` in version `v` of `home`.
/// `None` if there is no such dict, or it may have keys that can't be read.
fn dict_keys<'a>(home: &FileAnalysis<'a>, v: usize, name: &str) -> Option<Keys<'a>> {
    let src = home.src[v];
    let tree = home.tree(v).filter(|_| home.tree_ok(v))?;
    let mut dicts = children(tree.root_node())
        .into_iter()
        .filter(|n| n.kind() == "expression_statement")
        .filter_map(|n| n.named_child(0))
        .filter(|n| n.kind() == "assignment" && field(*n, "left", src) == Some(name));
    let (Some(dict), None) = (dicts.next(), dicts.next()) else {
        return None;
    };
    let dict = dict.child_by_field_name("right")?;
    if dict.kind() != "dictionary" {
        return None;
    }
    let mut keys = Keys::new();
    for (key, value) in pairs(dict, src)? {
        let Some(key) = key else {
            continue;
        };
        let inner = (value.kind() == "dictionary")
            .then(|| pairs(value, src))
            .flatten()
            .map(|inner| inner.into_iter().filter_map(|(key, _)| key).collect());
        keys.entry(key).and_modify(|i| *i = None).or_insert(inner);
    }
    Some(keys)
}

/// The pairs of a dict literal: the text of the key, `None` for one that equals
/// no string, and the value. `None` if there may be keys that can't be read.
fn pairs<'t, 'a>(dict: Node<'t>, src: &'a str) -> Option<Vec<(Option<&'a str>, Node<'t>)>> {
    children(dict)
        .into_iter()
        .map(|pair| {
            if pair.kind() != "pair" {
                return None;
            }
            let key = pair.child_by_field_name("key")?;
            let text = if key.kind() == "string" {
                Some(plain_text(key, src)?)
            } else if is_plain_value(key) {
                None
            } else {
                return None;
            };
            Some((text, pair.child_by_field_name("value")?))
        })
        .collect()
}

/// The text of a string without a prefix, triple quotes or a backslash.
fn plain_text<'a>(string: Node, src: &'a str) -> Option<&'a str> {
    let (first, last) = (
        string.child(0)?,
        string.child(string.child_count().checked_sub(1)? as u32)?,
    );
    let plain = first.kind() == "string_start"
        && last.kind() == "string_end"
        && matches!(src.get(first.byte_range()), Some("\"" | "'"));
    src.get(first.end_byte()..last.start_byte())
        .filter(|text| plain && !text.contains('\\'))
}

/// Whether `node` is a literal that equals no string.
fn is_plain_value(node: Node) -> bool {
    matches!(node.kind(), "integer" | "float" | "true" | "false" | "none")
}

/// What the files do with a key in one version.
struct Uses {
    /// The reads of the key in each file that surely are of the dict, by its
    /// name or through its module.
    reads: Vec<usize>,
    /// There is a use of the key that may be of the dict, or that expects it
    /// to be missing.
    other: bool,
}

/// The uses of a key of `home`'s dict in version `v`. `None` if a file may
/// change the dict or bind its name in a way that can't be told.
fn uses<'a>(
    files: &[FileAnalysis<'a>],
    opaque: &[&str],
    home: &FileAnalysis<'a>,
    v: usize,
    target: Target,
) -> Option<Uses> {
    let mut all = Uses {
        reads: vec![0; files.len()],
        other: false,
    };
    for (f, reads) in files.iter().zip(&mut all.reads) {
        if f.lang == Language::Python && mentions(f.src[v], target.name) {
            let (n, other) = uses_in(files, opaque, f, home, v, target)?;
            *reads = n;
            all.other |= other;
        }
    }
    Some(all)
}

/// [`uses`] of one file that mentions the dict's name.
fn uses_in<'a>(
    files: &[FileAnalysis<'a>],
    opaque: &[&str],
    f: &FileAnalysis<'a>,
    home: &FileAnalysis<'a>,
    v: usize,
    target: Target,
) -> Option<(usize, bool)> {
    let name = target.name;
    let src = f.src[v];
    if !f.tree_ok(v) || DYNAMIC.iter().any(|word| mentions(src, word)) {
        return None;
    }
    let tree = f.tree(v)?;
    // `CFG` itself, and `m.CFG`.
    let (mut bare, mut member) = (Seen::default(), Seen::default());
    let (mut defs, mut binds) = (0, 0);
    let mut imports = Vec::new();
    let mut member_reads = Vec::new();
    let mut unsure = false;
    walk(&tree, |node| match node.kind() {
        "wildcard_import" => unsure = true,
        "string_content" => unsure |= names_dict(node, name, src),
        "identifier" if src.get(node.byte_range()) == Some(name) => match role(node) {
            Role::Use => bare.add(use_of(node, target, src)),
            Role::Member(node) => {
                let found = use_of(node, target, src);
                if matches!(found, Use::Read) {
                    member_reads.push(node);
                }
                member.add(found);
            }
            Role::Define => defs += 1,
            Role::Bind => binds += 1,
            Role::Import(module) => imports.push(module),
            Role::Unsure => unsure = true,
        },
        _ => {}
    });
    if unsure || member.unsure {
        return None;
    }
    // The reads through a name that surely is the home module.
    let mut through = 0;
    let mut is_home_module: HashMap<&str, bool> = HashMap::new();
    for read in &member_reads {
        let object = read.child_by_field_name("object");
        let Some(object) = object.filter(|o| o.kind() == "identifier") else {
            continue;
        };
        let Some(object) = src.get(object.byte_range()) else {
            continue;
        };
        let sure = *is_home_module.entry(object).or_insert_with(|| {
            module_of(&tree, object, src).is_some_and(|import| {
                reaches_import(files, opaque, f, home, v, &import) == Some(true)
            })
        });
        through += usize::from(sure);
    }
    let mut other = member.guarded || member.may_fail || through < member.reads;
    if member.guarded {
        through = 0;
    }
    let is_home = std::ptr::eq(f, home);
    let ours = match (defs, binds, imports.as_slice()) {
        (1, 0, []) if is_home => true,
        (0, 0, [module]) if !is_home => reaches(files, f, home, v, *module)?,
        // Only `m.CFG`, a comment or a string.
        (0, 0, []) if !is_home && !bare.any => return Some((through, other)),
        // A name of its own.
        (_, _, []) if !is_home && defs + binds > 0 => return Some((through, other)),
        _ => return None,
    };
    if bare.unsure {
        return None;
    }
    other |= bare.guarded || (!ours && bare.reads > 0);
    let reads = match ours {
        true if bare.guarded || member.guarded => 0,
        true => bare.reads + through,
        false => through,
    };
    // A read that may fail makes `other` true, but hides no other read.
    Some((reads, other || bare.may_fail))
}

/// The module that a top-level import binds a name to.
enum Import<'t> {
    /// `import M` or `import M as name`: the `dotted_name` of `M`.
    Module(Node<'t>),
    /// `from package import name` or `from package import M as name`, which is
    /// a module only if the package binds no such name itself.
    Member { package: Node<'t>, name: Node<'t> },
}

/// The module that `name` surely is everywhere in the file: that of its one
/// top-level import, when nothing else can bind `name`. Any use that is not
/// known to be harmless gives `None`.
fn module_of<'t>(tree: &'t Tree, name: &str, src: &str) -> Option<Import<'t>> {
    let mut module = None;
    let mut sure = true;
    walk(tree, |node| {
        if !sure || node.kind() != "identifier" || src.get(node.byte_range()) != Some(name) {
            return;
        }
        if let Some(found) = module_import(node) {
            sure = module.replace(found).is_none();
        } else {
            sure = keeps_binding(node);
        }
    });
    let module = module.filter(|_| sure)?;
    if let Import::Member { name, .. } = &module {
        // `p.m = x` may change what `from p import m` finds.
        let member = src.get(name.byte_range())?;
        let mut written = false;
        walk(tree, |node| {
            written |= node.kind() == "attribute"
                && field(node, "attribute", src) == Some(member)
                && is_written(node);
        });
        if written {
            return None;
        }
    }
    Some(module)
}

/// The module that a top-level import binds `name` to. `import p.m` binds `p`,
/// but is not taken for one: it says nothing of what `p` holds.
fn module_import(name: Node) -> Option<Import> {
    let item = name.parent()?;
    let module = match item.kind() {
        "dotted_name" if item.named_child_count() == 1 => item,
        "aliased_import" if item.child_by_field_name("alias") == Some(name) => {
            item.child_by_field_name("name")?
        }
        _ => return None,
    };
    let statement = item.parent()?;
    if statement.parent()?.kind() != "module" {
        return None;
    }
    match statement.kind() {
        "import_statement" => Some(Import::Module(module)),
        "import_from_statement" => {
            let package = statement.child_by_field_name("module_name")?;
            // The `m` of `from m import x` binds nothing.
            (package != item && module.named_child_count() == 1).then_some(Import::Member {
                package,
                name: module,
            })
        }
        _ => None,
    }
}

/// Whether `name` surely binds nothing: `name.x`, `x.name`, `f(name=1)` and
/// `from name import x`.
fn keeps_binding(name: Node) -> bool {
    let Some(parent) = name.parent() else {
        return false;
    };
    match parent.kind() {
        "attribute" => true,
        "keyword_argument" => parent.child_by_field_name("name") == Some(name),
        "dotted_name" if parent.named_child_count() == 1 => parent.parent().is_some_and(|s| {
            s.kind() == "import_from_statement"
                && s.child_by_field_name("module_name") == Some(parent)
        }),
        _ => false,
    }
}

/// The uses of one spelling of the dict in a file.
#[derive(Default)]
struct Seen {
    any: bool,
    /// Reads of the key.
    reads: usize,
    /// There is a read of the key that may be there to fail.
    may_fail: bool,
    /// The file tests whether the dict has the key, or may.
    guarded: bool,
    /// There is a use that may change the dict or pass it on.
    unsure: bool,
}

impl Seen {
    fn add(&mut self, found: Use) {
        self.any = true;
        match found {
            Use::Harmless => {}
            Use::Read => self.reads += 1,
            Use::MayFail => self.may_fail = true,
            Use::Guard => self.guarded = true,
            Use::Unsure => self.unsure = true,
        }
    }
}

/// What an identifier with the dict's name is.
enum Role<'t> {
    /// The variable, not bound here.
    Use,
    /// The attribute of this node (`m.CFG`).
    Member(Node<'t>),
    /// The target of a top-level assignment.
    Define,
    /// Bound in another way: a parameter, a local, a function.
    Bind,
    /// A top-level `from module import` binds it, without an alias.
    Import(Node<'t>),
    /// An import that can't be followed, or a keyword (`f(CFG=1)`).
    Unsure,
}

fn role(node: Node) -> Role {
    let Some(parent) = node.parent() else {
        return Role::Unsure;
    };
    let is = |field: &str| parent.child_by_field_name(field) == Some(node);
    let binds = match parent.kind() {
        "attribute" if is("attribute") => return Role::Member(parent),
        "dotted_name" => return imported(parent).map_or(Role::Unsure, Role::Import),
        "aliased_import" => return Role::Unsure,
        "keyword_argument" if is("name") => return Role::Unsure,
        "assignment" if is("left") => {
            let statement = parent
                .parent()
                .filter(|s| s.kind() == "expression_statement");
            let top = statement
                .and_then(|s| s.parent())
                .is_some_and(|m| m.kind() == "module");
            return if top { Role::Define } else { Role::Bind };
        }
        "for_statement" | "for_in_clause" => is("left"),
        "default_parameter" | "typed_default_parameter" | "named_expression" => is("name"),
        "function_definition" | "class_definition" => is("name"),
        "parameters"
        | "lambda_parameters"
        | "typed_parameter"
        | "as_pattern_target"
        | "pattern_list"
        | "tuple_pattern"
        | "list_pattern"
        | "list_splat_pattern"
        | "dictionary_splat_pattern" => true,
        _ => false,
    };
    if binds {
        Role::Bind
    } else {
        Role::Use
    }
}

/// The module of the top-level `from M import name` that `name`, a
/// `dotted_name`, is imported by without an alias.
fn imported(name: Node) -> Option<Node> {
    let statement = name.parent()?;
    if statement.kind() != "import_from_statement"
        || name.named_child_count() != 1
        || statement.parent()?.kind() != "module"
    {
        return None;
    }
    let module = statement.child_by_field_name("module_name")?;
    (module != name).then_some(module)
}

/// What an expression does with the dict it names.
enum Use {
    /// It neither changes the dict nor reads the key by name.
    Harmless,
    /// It reads the key.
    Read,
    /// It reads the key where a `KeyError` may be expected, or never.
    MayFail,
    /// It tests whether the dict has the key, or may.
    Guard,
    /// It changes the dict or passes it on, or may.
    Unsure,
}

/// The use of the target's dict in the expression around `node`, `CFG` or
/// `m.CFG`.
fn use_of(node: Node, target: Target, src: &str) -> Use {
    let text = target.text;
    let Some(outer) = target.outer else {
        return dict_use(node, text, src);
    };
    let Some(parent) = node.parent() else {
        return Use::Unsure;
    };
    let is = |field: &str| parent.child_by_field_name(field) == Some(node);
    match parent.kind() {
        "subscript" if is("value") => {
            if is_written(parent) {
                return Use::Unsure;
            }
            match children(parent).as_slice() {
                [_, i] if string(*i, src) == Some(outer) => dict_use(parent, text, src),
                [_, i] if is_plain_value(*i) || string(*i, src).is_some() => Use::Harmless,
                // `CFG[k]` may be the inner dict.
                _ => Use::Unsure,
            }
        }
        "attribute" if is("object") => outer_method_use(parent, outer, src).unwrap_or(Use::Unsure),
        _ => dict_use(node, text, src),
    }
}

/// [`method_use`] of the dict around the target's: only a call that surely
/// doesn't hand out the value of `outer`.
fn outer_method_use(attribute: Node, outer: &str, src: &str) -> Option<Use> {
    match field(attribute, "attribute", src)? {
        "get" => method_use(attribute, outer, src).filter(|u| matches!(u, Use::Harmless)),
        "keys" => method_use(attribute, outer, src),
        _ => None,
    }
}

/// The use of a dict in the expression around `node`, which is the dict.
fn dict_use(node: Node, key: &str, src: &str) -> Use {
    let Some(parent) = node.parent() else {
        return Use::Unsure;
    };
    let is = |field: &str| parent.child_by_field_name(field) == Some(node);
    match parent.kind() {
        "subscript" if is("value") => {
            let index = children(parent);
            if is_written(parent) {
                Use::Unsure
            } else if !matches!(index.as_slice(), [_, i] if string(*i, src) == Some(key)) {
                Use::Harmless
            } else if may_fail(parent, src) {
                Use::MayFail
            } else {
                Use::Read
            }
        }
        "attribute" if is("object") => method_use(parent, key, src).unwrap_or(Use::Unsure),
        "comparison_operator" if is_membership(parent, node, src) => Use::Guard,
        // The names it binds are the left side, see `role`.
        "for_statement" if is("right") => Use::Harmless,
        "for_in_clause" if !is("left") => Use::Harmless,
        "argument_list" => {
            let len = parent.parent().is_some_and(|call| {
                call.kind() == "call" && field(call, "function", src) == Some("len")
            });
            if len && children(parent).len() == 1 {
                Use::Harmless
            } else {
                Use::Unsure
            }
        }
        _ => Use::Unsure,
    }
}

/// The use of the dict in `CFG.get(..)` and other calls that only read it.
/// `None` for any other attribute.
fn method_use(attribute: Node, key: &str, src: &str) -> Option<Use> {
    let call = attribute.parent()?;
    if call.kind() != "call" || call.child_by_field_name("function") != Some(attribute) {
        return None;
    }
    let guard = match field(attribute, "attribute", src)? {
        "get" => {
            let arguments = children(call.child_by_field_name("arguments")?);
            let first = arguments.first();
            let another = first.is_some_and(|a| {
                is_plain_value(*a) || string(*a, src).is_some_and(|text| text != key)
            });
            !another
        }
        // `"port" in CFG.keys()`; only a loop surely tests no key.
        "keys" | "values" | "items" => !call
            .parent()
            .is_some_and(|p| matches!(p.kind(), "for_statement" | "for_in_clause")),
        _ => return None,
    };
    Some(if guard { Use::Guard } else { Use::Harmless })
}

/// Whether `comparison` is `x in dict` or `x not in dict`.
fn is_membership(comparison: Node, dict: Node, src: &str) -> bool {
    let operator = field(comparison, "operators", src).unwrap_or_default();
    let is_in = matches!(
        operator.split_whitespace().collect::<Vec<_>>().as_slice(),
        ["in"] | ["not", "in"]
    );
    is_in && matches!(children(comparison).as_slice(), [_, right] if *right == dict)
}

/// Whether a statement assigns to or deletes `subscript`, alone or in a list
/// of targets.
fn is_written(subscript: Node) -> bool {
    let mut node = subscript;
    while let Some(parent) = node.parent() {
        match parent.kind() {
            "tuple"
            | "list"
            | "expression_list"
            | "parenthesized_expression"
            | "pattern_list"
            | "tuple_pattern"
            | "list_pattern"
            | "list_splat"
            | "list_splat_pattern" => {
                node = parent;
            }
            "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => {
                return parent.child_by_field_name("left") == Some(node);
            }
            kind => return matches!(kind, "delete_statement" | "as_pattern_target"),
        }
    }
    false
}

/// Whether the read may be there to fail, or never run.
fn may_fail(read: Node, src: &str) -> bool {
    let mut above = read.parent();
    while let Some(n) = above {
        match n.kind() {
            "try_statement" | "lambda" => return true,
            // `pytest.raises`, `assertRaises`, `contextlib.suppress`
            "with_statement"
                if src
                    .get(n.byte_range())
                    .map_or(true, |t| t.contains("aises") || t.contains("suppress")) =>
            {
                return true;
            }
            _ => above = n.parent(),
        }
    }
    false
}

/// Whether the text of a string names the dict (`"CFG"`, `"a.CFG"`), but not
/// in `__all__`.
fn names_dict(content: Node, name: &str, src: &str) -> bool {
    let names = src
        .get(content.byte_range())
        .and_then(|text| text.strip_suffix(name))
        .is_some_and(|before| before.is_empty() || before.ends_with('.'));
    let exported = || {
        let list = content.parent()?.parent()?;
        let assignment = list.parent()?;
        Some(
            matches!(list.kind(), "list" | "tuple")
                && matches!(assignment.kind(), "assignment" | "augmented_assignment")
                && field(assignment, "left", src) == Some("__all__"),
        )
    };
    names && !exported().unwrap_or(false)
}

/// Whether `module`, which `f` imports from, is `home` in version `v`. `None`
/// if it can't be read or may be one of two files.
fn reaches<'a>(
    files: &[FileAnalysis<'a>],
    f: &FileAnalysis<'a>,
    home: &FileAnalysis<'a>,
    v: usize,
    module: Node,
) -> Option<bool> {
    let path = f.path?;
    let paths = py_module_paths(module, path, f.src[v])?;
    let only_home = only_home(files, home, v, &paths)?;
    // `from a import CFG` in `p/b.py` may mean a `p/a.py` the merge left alone.
    let dir = |path: &'_ str| path.rsplit_once('/').map_or(0, |(dir, _)| dir.len());
    let beside = |other: &str| path.get(..dir(path)) == other.get(..dir(other));
    let short = module.kind() == "dotted_name" && module.named_child_count() == 1;
    Some(only_home && (!short || home.path.is_some_and(beside)))
}

/// Whether `home` is the one file of the merge at any of `paths` in version
/// `v`. `None` if there are more.
fn only_home<'a>(
    files: &[FileAnalysis<'a>],
    home: &FileAnalysis<'a>,
    v: usize,
    paths: &[String],
) -> Option<bool> {
    let mut present = files.iter().filter(|m| {
        m.lang == Language::Python
            && !m.src[v].is_empty()
            && m.path.is_some_and(|p| paths.iter().any(|c| c == p))
    });
    match (present.next(), present.next()) {
        (Some(only), None) => Some(std::ptr::eq(only, home)),
        (None, _) => Some(false),
        _ => None,
    }
}

/// [`reaches`] for an import of a module itself, whose packages must also keep
/// its name.
fn reaches_import<'a>(
    files: &[FileAnalysis<'a>],
    opaque: &[&str],
    f: &FileAnalysis<'a>,
    home: &FileAnalysis<'a>,
    v: usize,
    import: &Import,
) -> Option<bool> {
    let (is_home, packages) = match *import {
        Import::Module(module) => (
            reaches(files, f, home, v, module)?,
            module.named_child_count().saturating_sub(1),
        ),
        Import::Member { package, name } => {
            let src = f.src[v];
            let name = src.get(name.byte_range())?;
            let paths: Vec<String> = py_module_paths(package, f.path?, src)?
                .iter()
                .filter_map(|path| path.strip_suffix("__init__.py"))
                .filter(|dir| dir.is_empty() || dir.ends_with('/'))
                .flat_map(|dir| {
                    [
                        format!("{dir}{name}.py"),
                        format!("{dir}{name}/__init__.py"),
                    ]
                })
                .collect();
            (only_home(files, home, v, &paths)?, 1)
        }
    };
    Some(is_home && package_keeps(files, opaque, home, v, packages))
}

/// Whether, in version `v`, none of the `depth` innermost packages around
/// `home` seems to bind the name of the package or module below it, as far as
/// the files of the merge tell.
fn package_keeps(
    files: &[FileAnalysis],
    opaque: &[&str],
    home: &FileAnalysis,
    v: usize,
    depth: usize,
) -> bool {
    let Some(path) = home.path.and_then(|p| p.strip_suffix(".py")) else {
        return false;
    };
    let mut below = path.strip_suffix("/__init__").unwrap_or(path);
    for _ in 0..depth {
        let (dir, name) = below.rsplit_once('/').unwrap_or(("", below));
        let (module, init) = if dir.is_empty() {
            (None, "__init__.py".to_string())
        } else {
            (Some(format!("{dir}.py")), format!("{dir}/__init__.py"))
        };
        let doubt = files.iter().any(|f| {
            !f.src[v].is_empty()
                && f.path.is_some_and(|p| {
                    Some(p) == module.as_deref() || (p == init && may_bind(f, v, name))
                })
        });
        // An `__init__.py` that does not parse or is too large is one of these,
        // without its path.
        let unread = |text: &&str| {
            mentions(text, name)
                || mentions(text, "__getattr__")
                || text.contains("import *")
                || !is_not_python(text)
        };
        if doubt || opaque.iter().any(unread) {
            return false;
        }
        below = dir;
    }
    true
}

/// Whether a text that could not be analyzed is surely no Python file: it is
/// empty, the names of a YAML file (one on each line), a script with another
/// `#!`, JSON, or has a table header of TOML or INI (`[tool.x]`).
fn is_not_python(text: &str) -> bool {
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let first = text.lines().next().unwrap_or_default();
    text.lines().all(|line| line.chars().all(is_word))
        || (first.starts_with("#!") && !first.contains("python"))
        || text.starts_with('{')
        || text
            .lines()
            .any(|line| line.starts_with('[') && line.trim_end().ends_with(']'))
}

/// Whether the package file `init` may bind `name` in version `v`.
fn may_bind(init: &FileAnalysis, v: usize, name: &str) -> bool {
    let src = init.src[v];
    if !init.tree_ok(v)
        || mentions(src, name)
        || DYNAMIC.iter().chain(LAZY).any(|word| mentions(src, word))
    {
        return true;
    }
    let Some(tree) = init.tree(v) else {
        return true;
    };
    let mut star = false;
    walk(&tree, |node| star |= node.kind() == "wildcard_import");
    star
}

/// The text of `node` if it is a plain string.
fn string<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    (node.kind() == "string")
        .then(|| plain_text(node, src))
        .flatten()
}

/// The text of a field of `node`.
fn field<'a>(node: Node, name: &str, src: &'a str) -> Option<&'a str> {
    src.get(node.child_by_field_name(name)?.byte_range())
}

/// The named children of `node` without comments.
fn children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|n| !n.is_extra())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::{analyze, OURS, THEIRS};
    use super::*;

    const BOTH: &str = "CFG = {\n    \"host\": 1,\n    \"port\": 2,\n}\n";
    const HOST: &str = "CFG = {\n    \"host\": 1,\n}\n";
    const NESTED: &str = "CFG = {\"d\": {\"x\": 1, \"y\": 2}}\n";
    const INNER_LOST: &str = "CFG = {\"d\": {\"y\": 2}}\n";

    /// What [`lost_candidates`] finds, which can't reach a tree.
    fn found(src: [&str; 4]) -> [Vec<(String, String)>; 2] {
        let f = analyze(Language::Python, None, src).unwrap();
        [(OURS, THEIRS), (THEIRS, OURS)].map(|(x, y)| {
            lost_candidates(&f.src, &f.entities, &f.defs, x, y)
                .into_iter()
                .map(|(name, key)| (name.to_string(), key.to_string()))
                .collect()
        })
    }

    #[test]
    fn a_removed_key_is_found_on_its_side() {
        let port = vec![("CFG".to_string(), "port".to_string())];
        assert_eq!(found([BOTH, HOST, BOTH, HOST]), [port.clone(), Vec::new()]);
        assert_eq!(found([BOTH, BOTH, HOST, HOST]), [Vec::new(), port.clone()]);
        let commented = BOTH.replace("    \"port\"", "    # \"port\"");
        let out = found([BOTH, &commented, BOTH, &commented]);
        assert_eq!(out, [port, Vec::new()]);
        let x = vec![("CFG".to_string(), "x".to_string())];
        let out = found([NESTED, INNER_LOST, NESTED, INNER_LOST]);
        assert_eq!(out, [x, Vec::new()]);
    }

    #[test]
    fn nothing_is_found_without_a_removed_key() {
        let read = format!("{BOTH}\nX = CFG[\"port\"]\n");
        let changed = BOTH.replace('2', "3");
        let requoted = BOTH.replace("\"port\"", "'port'");
        let inner_changed = NESTED.replace('1', "3");
        for src in [
            [NESTED, &inner_changed, NESTED, &inner_changed],
            [INNER_LOST, NESTED, INNER_LOST, NESTED],
            [BOTH; 4],
            [BOTH, &read, BOTH, &read],
            [HOST, BOTH, HOST, BOTH],
            [BOTH, &changed, BOTH, &changed],
            [BOTH, &requoted, BOTH, &requoted],
            [BOTH, HOST, HOST, HOST],
            [BOTH, HOST, BOTH, BOTH],
            [BOTH, "", BOTH, ""],
        ] {
            assert_eq!(found(src), [Vec::new(), Vec::new()], "{src:?}");
        }
    }

    #[test]
    fn quoted_keys_tries_every_quote() {
        let text = "{\n    'a': 1,  # it's\n    \"b\"\n    : 'c', \"é\" : \"d,\n# \"e\": 1\n}";
        let mut keys: Vec<&str> = quoted_keys(text).into_iter().collect();
        keys.sort_unstable();
        assert_eq!(keys, ["a", "b", "é"]);
    }
}
