//! Contract changes between two versions of one file (bead yonk-dff.28.1).
//!
//! [`contract_changes`] lists the entities whose *contract* changed between a
//! base and a tip version of a file: what code elsewhere relies on when it
//! calls a function, builds a value of a type or imports a name. Body-only
//! edits, comments and formatting are not contract changes.
//!
//! # How
//!
//! Each version is parsed once (`parse_with_tree`). Its entities are paired
//! with the merge's own matcher ([`match_entities_with`]), so a rename here is
//! a rename for the merge too. From the same tree, each version's
//! *contracts* are read: for a function or method, its parameters and return
//! type; for a class, interface, struct or object type, its fields; for any
//! named top-level value, its name and visibility. A contract belongs to the
//! entity whose span holds its name and whose name ends in it.
//!
//! Parameters and types are compared as token sequences (comments dropped,
//! whitespace ignored), so a reformat is never a change. Fields follow the
//! rule of `checks/fields.rs`: a TypeScript property without `?` is
//! required, a Go struct field never is (keyed literals may omit any), a Go
//! interface method always is. A field added as optional is not a change.
//! Rust and Java follow the same idea; their modules say how.
//!
//! Parameter lists and type members are read by the same readers as the
//! arity and fields merge checks (`js_param_list`, `py_param_list`,
//! `go_param_list`, `ts_object_members`, `go_struct_members`), and class
//! fields by the readers beside them (`ts_class_fields`,
//! `py_class_fields`), so a heads-up and a merge finding never disagree on
//! what a parameter or a field is. The checks reduce what they read to an argument-count range or
//! a set of field names; a heads-up keeps each entry's text (names,
//! defaults, types).
//!
//! # Failure
//!
//! Only TypeScript, TSX, JavaScript, Python, Go, Rust and Java are read
//! (Rust in `contract/rust.rs`, Java in `contract/java.rs`). Any other
//! language, a syntax error in either version, or a file over
//! [`MAX_FILE_BYTES`] yields an empty list: a missed heads-up is fine, a
//! crash is not.

use std::collections::HashMap;
use std::fmt;
use std::path::Path;

use serde::Serialize;
use tree_sitter::Node;

use crate::checks::arity::{go_param_list, js_param_list, py_param_list};
use crate::checks::fields::{
    go_struct_members, py_class_fields, ts_class_fields, ts_object_members,
};
use crate::matching::{match_entities_with, Change, MatchOptions, Sources};
use crate::parse::{parse_with_tree, written_key};
use crate::{Entity, EntityKind, Language};

mod java; // bead yonk-bro7
mod rust; // bead yonk-bro7

/// Files larger than this (either version) are not read, like the merge
/// driver's default `max_file_bytes`.
pub const MAX_FILE_BYTES: usize = 1024 * 1024;

/// Longest `before`/`after` signature, in characters.
pub const MAX_SIGNATURE_CHARS: usize = 160;

/// What about an entity's contract changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ContractKind {
    /// Parameters: count, names, types, required/optional or defaults (and
    /// type parameters of a function or type).
    Params,
    /// The return type annotation.
    ReturnType,
    /// Fields of a struct, interface, class or object type: one removed or
    /// retyped, or one added (or made) required.
    Fields,
    /// Renamed: the matcher paired it with an entity of another name.
    Renamed,
    /// Deleted, and not renamed.
    Removed,
    /// Less visible: exported to unexported, public to protected or private.
    Visibility,
}

impl ContractKind {
    /// Lower-case name, as in JSON.
    pub fn name(self) -> &'static str {
        match self {
            ContractKind::Params => "params",
            ContractKind::ReturnType => "return_type",
            ContractKind::Fields => "fields",
            ContractKind::Renamed => "renamed",
            ContractKind::Removed => "removed",
            ContractKind::Visibility => "visibility",
        }
    }
}

/// One contract change of one entity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ContractChange {
    /// The entity's name in the base version (`parse`, `Cart.add`): the name
    /// code elsewhere uses.
    pub entity: String,
    pub kind: ContractKind,
    /// The one-line signature in base, trimmed to [`MAX_SIGNATURE_CHARS`].
    /// For a type, its header followed by its fields: `interface User { id:
    /// number; name?: string }`.
    pub before: Option<String>,
    /// The one-line signature in tip; `None` for [`ContractKind::Removed`].
    pub after: Option<String>,
    /// The tip name of a renamed entity (set on every change of it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_name: Option<String>,
    /// Removed or retyped field names to check alongside positional uses. `None` means
    /// every use matters, including when a field was added or made required.
    /// Internal scan state, not part of the report's JSON schema.
    #[serde(skip)]
    pub fields: Option<Vec<String>>,
}

/// Why [`contract_changes`] failed. No case exists yet: an unsupported
/// language, a parse error or a big file all give an empty list instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContractError {}

impl fmt::Display for ContractError {
    fn fmt(&self, _: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {}
    }
}

impl std::error::Error for ContractError {}

/// The contract changes from `base` to `tip` of the file at `path`, in tip
/// order (removed entities where they stood). `lang` overrides the language
/// detected from `path`.
///
/// Never panics; an unsupported language, a syntax error in either version
/// or a file over [`MAX_FILE_BYTES`] gives `Ok(vec![])`.
pub fn contract_changes(
    path: &str,
    base: &str,
    tip: &str,
    lang: Option<Language>,
) -> Result<Vec<ContractChange>, ContractError> {
    let Some(lang) = lang.or_else(|| Language::from_path(Path::new(path))) else {
        return Ok(Vec::new());
    };
    let Some(fam) = family(lang) else {
        return Ok(Vec::new());
    };
    if base.len() > MAX_FILE_BYTES || tip.len() > MAX_FILE_BYTES || base == tip {
        return Ok(Vec::new());
    }
    let (Ok(old), Ok(new)) = (parse_with_tree(lang, base), parse_with_tree(lang, tip)) else {
        return Ok(Vec::new());
    };
    let old_c = collect(fam, old.tree.root_node(), base);
    let new_c = collect(fam, new.tree.root_node(), tip);
    let named = |v: Vec<Entity>| -> Vec<Entity> {
        v.into_iter()
            .filter(|e| e.kind != EntityKind::Interstitial)
            .collect()
    };
    let (old_e, mut new_e) = (named(old.entities), named(new.entities));
    align_kinds(&old_e, &mut new_e);
    Ok(diff(lang, base, tip, &old_e, &new_e, &old_c, &new_c))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    Ts,
    Python,
    Go,
    Rust,
    Java,
}

fn family(lang: Language) -> Option<Family> {
    if lang == Language::TypeScript || lang == Language::Tsx || lang == Language::JavaScript {
        Some(Family::Ts)
    } else if lang == Language::Python {
        Some(Family::Python)
    } else if lang == Language::Go {
        Some(Family::Go)
    } else if lang.name() == "rust" {
        Some(Family::Rust)
    } else if lang.name() == "java" {
        Some(Family::Java)
    } else {
        None
    }
}

/// Give a tip entity the kind its name has in base, when each version
/// declares the name as one kind only. The matcher keys on kind and name, but
/// the kind follows the layout (a comment after the member of a TypeScript
/// interface makes it a `Type` instead of a `Class`): without this the entity
/// reads as gone, and may be paired as a rename of its unrelated neighbour.
fn align_kinds(old: &[Entity], new: &mut [Entity]) {
    fn kinds(es: &[Entity]) -> HashMap<&str, Option<EntityKind>> {
        let mut map = HashMap::with_capacity(es.len());
        for e in es {
            map.entry(e.name.as_str())
                .and_modify(|k| {
                    if *k != Some(e.kind) {
                        *k = None;
                    }
                })
                .or_insert(Some(e.kind));
        }
        map
    }
    let old = kinds(old);
    let aligned: Vec<Option<EntityKind>> = {
        let now = kinds(new);
        new.iter()
            .map(|e| {
                let name = e.name.as_str();
                now.get(name).copied().flatten()?;
                old.get(name).copied().flatten()
            })
            .collect()
    };
    for (e, kind) in new.iter_mut().zip(aligned) {
        if let Some(kind) = kind {
            e.kind = kind;
        }
    }
}

/// Pair the entities of both versions and compare their contracts.
fn diff(
    lang: Language,
    base: &str,
    tip: &str,
    old_e: &[Entity],
    new_e: &[Entity],
    old_c: &[Contract],
    new_c: &[Contract],
) -> Vec<ContractChange> {
    // Two-way through the three-way matcher, as `entity_diff` does: theirs
    // is the base unchanged, so ours carries every change.
    let src = Sources {
        base,
        ours: tip,
        theirs: base,
    };
    let matched = match_entities_with(old_e, new_e, old_e, src, &MatchOptions::for_language(lang));
    // Names declared more than once (TypeScript overloads, a Python
    // property's getter and setter) get entities numbered by position
    // (`f`, `f#2`): they are compared as a group, not pair by pair.
    let mut groups: Vec<&str> = Vec::new();
    for e in old_e.iter().chain(new_e) {
        if let Some(g) = ordinal_base(&e.name) {
            if !groups.contains(&g) {
                groups.push(g);
            }
        }
    }
    let grouped = |e: Option<&Entity>| e.is_some_and(|e| groups.contains(&strip_ordinal(&e.name)));
    let mut out = Vec::new();
    for m in matched {
        let o = m.base.and_then(|i| old_e.get(i));
        let n = m.ours.index.and_then(|i| new_e.get(i));
        if grouped(o) || grouped(n) {
            continue;
        }
        match (&m.ours.change, o, n) {
            (Change::Deleted, Some(oe), None) => {
                let Some((oc, _)) = contract_of(oe, old_c) else {
                    continue;
                };
                // Same name, other entity kind (`function f` to `const f =
                // () =>`): compare instead of calling it removed.
                let twin = new_e
                    .iter()
                    .filter(|e| e.name == oe.name)
                    .find_map(|e| contract_of(e, new_c));
                match twin {
                    Some(nc) => compare(&oe.name, None, (oc, false), nc, &mut out),
                    None => out.push(ContractChange {
                        entity: oe.name.clone(),
                        kind: ContractKind::Removed,
                        before: Some(oc.signature()),
                        after: None,
                        new_name: None,
                        fields: None,
                    }),
                }
            }
            (Change::Added | Change::Absent, _, _) => {}
            (change, Some(oe), Some(ne)) => {
                let (Some(oc), Some(nc)) = (contract_of(oe, old_c), contract_of(ne, new_c)) else {
                    continue;
                };
                let renamed = matches!(change, Change::Renamed { .. }) && oe.name != ne.name;
                let new_name = renamed.then(|| ne.name.clone());
                if renamed {
                    out.push(ContractChange {
                        entity: oe.name.clone(),
                        kind: ContractKind::Renamed,
                        before: Some(oc.0.signature()),
                        after: Some(nc.0.signature()),
                        new_name: new_name.clone(),
                        fields: None,
                    });
                }
                compare(&oe.name, new_name, oc, nc, &mut out);
            }
            _ => {}
        }
    }
    for g in groups {
        compare_group(g, old_e, new_e, old_c, new_c, &mut out);
    }
    out
}

/// Compare every declaration of a name declared more than once, in order:
/// any parameter or return type that differs is reported once for the name.
fn compare_group(
    name: &str,
    old_e: &[Entity],
    new_e: &[Entity],
    old_c: &[Contract],
    new_c: &[Contract],
    out: &mut Vec<ContractChange>,
) {
    fn all<'c>(name: &str, es: &[Entity], cs: &'c [Contract]) -> Vec<&'c Contract> {
        es.iter()
            .filter(|e| strip_ordinal(&e.name) == name)
            .filter_map(|e| contract_of(e, cs).map(|(c, _)| c))
            .collect()
    }
    let (old, new) = (all(name, old_e, old_c), all(name, new_e, new_c));
    if old.is_empty() {
        return;
    }
    let sig = |cs: &[&Contract]| {
        let joined: Vec<String> = cs.iter().map(|c| c.signature()).collect();
        trim_chars(&joined.join(" | "))
    };
    let mut push = |kind, after| {
        out.push(ContractChange {
            entity: name.to_string(),
            kind,
            before: Some(sig(&old)),
            after,
            new_name: None,
            fields: None,
        })
    };
    if new.is_empty() {
        push(ContractKind::Removed, None);
        return;
    }
    let after = Some(sig(&new));
    let params = |cs: &[&Contract]| -> Vec<Option<Vec<String>>> {
        cs.iter()
            .map(|c| match &c.shape {
                Shape::Callable { params, .. } => Some(params.clone()),
                _ => None,
            })
            .collect()
    };
    let rets = |cs: &[&Contract]| -> Vec<Option<String>> {
        cs.iter()
            .map(|c| match &c.shape {
                Shape::Callable { ret, .. } => ret.clone(),
                _ => None,
            })
            .collect()
    };
    let generics_changed = old
        .iter()
        .map(|c| &c.generics)
        .ne(new.iter().map(|c| &c.generics));
    if params(&old) != params(&new) || generics_changed {
        push(ContractKind::Params, after.clone());
    }
    if rets(&old) != rets(&new) {
        push(ContractKind::ReturnType, after.clone());
    }
    let most = |cs: &[&Contract]| cs.iter().map(|c| c.exposure).max().unwrap_or(0);
    if most(&new) < most(&old) {
        push(ContractKind::Visibility, after);
    }
}

/// Push the changes between two contracts of the same entity.
fn compare(
    entity: &str,
    new_name: Option<String>,
    (oc, o_ambiguous): (&Contract, bool),
    (nc, n_ambiguous): (&Contract, bool),
    out: &mut Vec<ContractChange>,
) {
    let mut push = |kind, fields| {
        out.push(ContractChange {
            entity: entity.to_string(),
            kind,
            before: Some(oc.signature()),
            after: Some(nc.signature()),
            new_name: new_name.clone(),
            fields,
        })
    };
    if !o_ambiguous && !n_ambiguous {
        if oc.generics != nc.generics
            && !matches!(oc.shape, Shape::Callable { .. })
            && !matches!(nc.shape, Shape::Callable { .. })
        {
            push(ContractKind::Params, None);
        }
        match (&oc.shape, &nc.shape) {
            (
                Shape::Callable {
                    params: op,
                    ret: or,
                },
                Shape::Callable {
                    params: np,
                    ret: nr,
                },
            ) => {
                if op != np {
                    push(ContractKind::Params, None);
                }
                if or != nr {
                    push(ContractKind::ReturnType, None);
                }
            }
            (Shape::Fields(of), Shape::Fields(nf)) => {
                if let Some(fields) = fields_broke(of, nf) {
                    push(
                        ContractKind::Fields,
                        fields.filter(|_| !oc.positional && !nc.positional),
                    );
                }
            }
            (Shape::Callable { .. }, _) => push(ContractKind::Params, None),
            (Shape::Fields(_), _) => push(ContractKind::Fields, None),
            (Shape::Value, _) => {}
        }
    }
    if nc.exposure < oc.exposure {
        push(ContractKind::Visibility, None);
    }
}

/// How code written against `old` fields may break against `new`. The outer
/// `None` means nothing broke. The inner `None` means every use may break;
/// otherwise only uses naming one of the returned removed or retyped fields
/// may break. Names that are not identifiers widen, since a textual use scan
/// cannot find them reliably.
fn fields_broke(old: &[Field], new: &[Field]) -> Option<Option<Vec<String>>> {
    let find = |fs: &[Field], name: &str| fs.iter().position(|f| f.name == name);
    let mut names = Vec::new();
    let mut broke = false;
    for o in old {
        let removed_or_retyped = match find(new, &o.name).and_then(|i| new.get(i)) {
            None => true,
            Some(n) if n.required && !o.required => return Some(None),
            Some(n) => n.key != o.key,
        };
        if removed_or_retyped {
            broke = true;
            if !is_ident(&o.name) {
                return Some(None);
            }
            names.push(o.name.clone());
        }
    }
    if new
        .iter()
        .any(|n| n.required && find(old, &n.name).is_none())
    {
        return Some(None);
    }
    if !broke {
        return None;
    }
    names.sort();
    names.dedup();
    // Never let an empty filter suppress every use.
    if names.is_empty() {
        Some(None)
    } else {
        Some(Some(names))
    }
}

fn is_ident(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with(|c: char| c.is_ascii_digit())
        && s.chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

/// The contract read for `entity`: the one whose name lies in the entity's
/// span and equals the entity name's last part. The flag is set when there
/// are several (overloads in one entity): then only removal, rename and
/// visibility are judged.
fn contract_of<'c>(entity: &Entity, contracts: &'c [Contract]) -> Option<(&'c Contract, bool)> {
    let short = short_name(&entity.name);
    let from = contracts.partition_point(|c| c.name_at < entity.span.start);
    let mut found = contracts
        .get(from..)?
        .iter()
        .take_while(|c| c.name_at < entity.span.end)
        // A contract's name is as written, `'k'`; the entity's is its key, `k`.
        .filter(|c| c.name == short || written_key(&c.name).as_deref() == Some(short));
    let first = found.next()?;
    Some((first, found.next().is_some()))
}

/// The last part of a qualified entity name: `Cart.add` -> `add`,
/// `f#2` -> `f`.
fn short_name(name: &str) -> &str {
    let name = strip_ordinal(name);
    let tail = name.rsplit('/').next().unwrap_or(name);
    tail.rsplit('.').next().unwrap_or(tail)
}

/// `f` for `f#2`, the numbered entity of a name declared again; `None`
/// for any other name (`C.#secret` keeps its `#`).
fn ordinal_base(name: &str) -> Option<&str> {
    let (head, n) = name.rsplit_once('#')?;
    let numbered = !head.is_empty()
        && !head.ends_with('.')
        && !n.is_empty()
        && n.bytes().all(|b| b.is_ascii_digit());
    numbered.then_some(head)
}

fn strip_ordinal(name: &str) -> &str {
    ordinal_base(name).unwrap_or(name)
}

/// What one version says about one named declaration.
#[derive(Debug)]
struct Contract {
    /// The declared name, as written (`add`, not `Cart.add`).
    name: String,
    /// Where the name starts: ties the contract to its entity.
    name_at: usize,
    /// The declaration up to its body, on one line.
    head: String,
    /// How visible it is; higher is more visible. Only a drop is reported.
    exposure: u8,
    positional: bool,
    /// Type parameters and `where` clause of a type, as tokens.
    generics: Option<String>,
    shape: Shape,
}

#[derive(Debug)]
enum Shape {
    /// A function or method: each parameter's tokens (type parameters
    /// first, as one entry), and the return type's.
    Callable {
        params: Vec<String>,
        ret: Option<String>,
    },
    /// A class, interface, struct or object type.
    Fields(Vec<Field>),
    /// Any other named declaration: only removal, rename and visibility.
    Value,
}

#[derive(Debug)]
struct Field {
    name: String,
    /// Tokens of the whole member: name, `?`, type, Go tag.
    key: String,
    /// The member as written, on one line, for the signature.
    shown: String,
    /// Code building a value of the type must set it.
    required: bool,
}

impl Contract {
    /// The one-line signature: the head, plus the fields of a type.
    fn signature(&self) -> String {
        let mut s = self.head.clone();
        if let Shape::Fields(fields) = &self.shape {
            let body: Vec<&str> = fields.iter().map(|f| f.shown.as_str()).collect();
            s = if body.is_empty() {
                format!("{s} {{}}")
            } else {
                format!("{s} {{ {} }}", body.join("; "))
            };
        }
        trim_chars(&s)
    }
}

/// `s` cut to [`MAX_SIGNATURE_CHARS`] characters, ending in `…` when cut.
fn trim_chars(s: &str) -> String {
    if s.chars().count() <= MAX_SIGNATURE_CHARS {
        return s.to_string();
    }
    let mut out: String = s.chars().take(MAX_SIGNATURE_CHARS - 1).collect();
    out.push('…');
    out
}

/// Collapse whitespace runs into single spaces.
fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn text<'a>(n: Node, src: &'a str) -> &'a str {
    src.get(n.byte_range()).unwrap_or("")
}

/// The leaf tokens of `node`, comments dropped, joined by single spaces:
/// equal for two texts that differ only in whitespace, comments and a
/// trailing comma that means nothing ([`trailing_comma`]). A string or other
/// literal is one token, exactly as written: whitespace in it counts, and
/// some grammars give its text no node.
/// Iterative, so a deeply nested type can't overflow the stack.
fn tokens(node: Node, src: &str) -> String {
    let mut out = String::new();
    // Where the ignored commas of the open lists start, innermost last.
    let mut ignored: Vec<usize> = Vec::new();
    let mut c = node.walk();
    'walk: loop {
        let n = c.node();
        let comment = is_comment(n.kind());
        let literal = is_literal(n.kind());
        if n.kind() == "," && ignored.last() == Some(&n.start_byte()) {
            ignored.pop();
        } else if !comment && (literal || n.child_count() == 0) {
            let t = text(n, src);
            let t = if literal { t } else { t.trim() };
            if !t.is_empty() {
                if !out.is_empty() {
                    out.push(' ');
                }
                out.push_str(t);
            }
        }
        if !comment && !literal {
            ignored.extend(trailing_comma(n));
            if c.goto_first_child() {
                continue;
            }
        }
        loop {
            if c.depth() == 0 {
                break 'walk;
            }
            if c.goto_next_sibling() {
                continue 'walk;
            }
            if !c.goto_parent() {
                break 'walk;
            }
        }
    }
    out
}

/// Where the comma after the last entry of `list` starts, if it means
/// nothing: in type parameters and arguments, parameter lists (a Go result
/// too) and a Rust `where` clause. Not in a tuple, where `(u8,)` is not
/// `(u8)`.
fn trailing_comma(list: Node) -> Option<usize> {
    if !matches!(
        list.kind(),
        "type_parameters"
            | "type_parameter_list"
            | "type_arguments"
            | "formal_parameters"
            | "parameters"
            | "parameter_list"
            | "where_clause"
    ) {
        return None;
    }
    let mut c = list.walk();
    let last = list
        .children(&mut c)
        .filter(|ch| !is_comment(ch.kind()) && !matches!(ch.kind(), ">" | "]" | ")"))
        .last()?;
    (last.kind() == ",").then(|| last.start_byte())
}

/// The declaration from `outer` up to `body` (or all of it), on one line,
/// without the token that opens the body.
fn head(outer: Node, body: Option<Node>, src: &str) -> String {
    let end = body.map_or(outer.end_byte(), |b| b.start_byte());
    let raw = src.get(outer.start_byte()..end).unwrap_or("");
    let s = squash(raw);
    let mut t = s.as_str();
    loop {
        let before = t;
        t = t.trim_end();
        for tail in ["=>", "{", ":", ";", "="] {
            if let Some(rest) = t.strip_suffix(tail) {
                t = rest;
                break;
            }
        }
        if t == before {
            break;
        }
    }
    t.trim().to_string()
}

/// A comment node: `comment` in most grammars, `line_comment` and
/// `block_comment` in Rust and Java. Python's `line_continuation` (a
/// backslash line break) counts as one: it may stand anywhere and means
/// nothing.
fn is_comment(kind: &str) -> bool {
    matches!(
        kind,
        "comment" | "line_comment" | "block_comment" | "line_continuation"
    )
}

/// A string, character or regex literal, in any of the grammars read here.
fn is_literal(kind: &str) -> bool {
    matches!(
        kind,
        "string"
            | "template_string"
            | "template_literal_type"
            | "regex"
            | "interpreted_string_literal"
            | "raw_string_literal"
            | "rune_literal"
            | "string_literal"
            | "char_literal"
            | "character_literal"
    )
}

fn named_children(n: Node) -> Vec<Node> {
    let mut c = n.walk();
    n.named_children(&mut c)
        .filter(|ch| !is_comment(ch.kind()))
        .collect()
}

/// Every contract of a file, sorted by `name_at`.
fn collect(fam: Family, root: Node, src: &str) -> Vec<Contract> {
    let mut out = Vec::new();
    for top in named_children(root) {
        match fam {
            Family::Ts => ts_top(top, src, &mut out),
            Family::Python => py_stmt(top, src, false, &mut out),
            Family::Go => go_top(top, src, &mut out),
            Family::Rust => rust::item(top, src, None, &mut out),
            Family::Java => java::decl(top, src, java::Scope::TopLevel, &mut out),
        }
    }
    out.sort_by_key(|c| c.name_at);
    out
}

fn push(out: &mut Vec<Contract>, name: Node, src: &str, head: String, exposure: u8, shape: Shape) {
    out.push(Contract {
        name: text(name, src).to_string(),
        name_at: name.start_byte(),
        head,
        exposure,
        positional: false,
        generics: None,
        shape,
    });
}

// ---- TypeScript and JavaScript ------------------------------------------

/// Member visibility, highest first.
const PUBLIC: u8 = 2;
const PROTECTED: u8 = 1;
const PRIVATE: u8 = 0;

fn ts_top(node: Node, src: &str, out: &mut Vec<Contract>) {
    if node.kind() == "export_statement" {
        if let Some(d) = node.child_by_field_name("declaration") {
            ts_decl(d, node, src, 1, out);
        }
    } else {
        ts_decl(node, node, src, 0, out);
    }
}

fn ts_decl(node: Node, outer: Node, src: &str, exposure: u8, out: &mut Vec<Contract>) {
    let Some(name) = node.child_by_field_name("name") else {
        if matches!(node.kind(), "lexical_declaration" | "variable_declaration") {
            ts_variables(node, outer, src, exposure, out);
        }
        return;
    };
    match node.kind() {
        "function_declaration" | "generator_function_declaration" | "function_signature" => {
            let shape = ts_callable(node, src);
            let h = head(outer, node.child_by_field_name("body"), src);
            push(out, name, src, h, exposure, shape);
        }
        "class_declaration" | "abstract_class_declaration" => {
            let body = node.child_by_field_name("body");
            let h = head(outer, body, src);
            let fields = body.map_or_else(Vec::new, |b| ts_class_body(b, src, out));
            push(out, name, src, h, exposure, Shape::Fields(fields));
        }
        "interface_declaration" => {
            let body = node.child_by_field_name("body");
            let h = head(outer, body, src);
            let fields = body.map_or_else(Vec::new, |b| ts_fields(b, src));
            push(out, name, src, h, exposure, Shape::Fields(fields));
        }
        "type_alias_declaration" => match node.child_by_field_name("value") {
            Some(v) if v.kind() == "object_type" => {
                let h = head(outer, Some(v), src);
                push(
                    out,
                    name,
                    src,
                    h,
                    exposure,
                    Shape::Fields(ts_fields(v, src)),
                );
            }
            _ => {
                let h = head(outer, None, src);
                push(out, name, src, h, exposure, Shape::Value);
            }
        },
        "enum_declaration" => {
            let h = head(outer, node.child_by_field_name("body"), src);
            push(out, name, src, h, exposure, Shape::Value);
        }
        _ => {}
    }
}

/// `const f = (..) => ..`, `let x = 1`: one contract per declarator.
fn ts_variables(node: Node, outer: Node, src: &str, exposure: u8, out: &mut Vec<Contract>) {
    for d in named_children(node) {
        if d.kind() != "variable_declarator" {
            continue;
        }
        let Some(name) = d.child_by_field_name("name") else {
            continue;
        };
        if name.kind() != "identifier" {
            continue;
        }
        match d.child_by_field_name("value") {
            Some(v)
                if matches!(
                    v.kind(),
                    "arrow_function" | "function_expression" | "function" | "generator_function"
                ) =>
            {
                let h = head(outer, v.child_by_field_name("body"), src);
                push(out, name, src, h, exposure, ts_callable(v, src));
            }
            v => {
                let h = head(outer, v, src);
                push(out, name, src, h, exposure, Shape::Value);
            }
        }
    }
}

/// Parameters and return type of a TypeScript or JavaScript function-like
/// node.
fn ts_callable(f: Node, src: &str) -> Shape {
    let mut params = Vec::new();
    if let Some(tp) = f.child_by_field_name("type_parameters") {
        params.push(tokens(tp, src));
    }
    if let Some(ps) = f.child_by_field_name("parameters") {
        params.extend(
            js_param_list(ps, src)
                .into_iter()
                .map(|p| tokens(p.node, src)),
        );
    } else if let Some(p) = f.child_by_field_name("parameter") {
        // `x => ..`
        params.push(tokens(p, src));
    }
    let ret = f.child_by_field_name("return_type").map(|r| tokens(r, src));
    Shape::Callable { params, ret }
}

/// A class member's visibility: `private`/`#x` and `protected` drop it.
fn ts_member_exposure(m: Node, src: &str) -> u8 {
    let mut c = m.walk();
    for ch in m.children(&mut c) {
        if ch.kind() == "accessibility_modifier" {
            return match text(ch, src) {
                "private" => PRIVATE,
                "protected" => PROTECTED,
                _ => PUBLIC,
            };
        }
    }
    let name = m
        .child_by_field_name("name")
        .or_else(|| m.child_by_field_name("property"));
    if name.is_some_and(|n| n.kind() == "private_property_identifier") {
        PRIVATE
    } else {
        PUBLIC
    }
}

/// The non-private fields of a class body, read by the shared
/// `ts_class_fields` (named as an interface member is, a computed key by
/// its text); its methods go to `out`.
fn ts_class_body(body: Node, src: &str, out: &mut Vec<Contract>) -> Vec<Field> {
    for m in named_children(body) {
        if matches!(
            m.kind(),
            "method_definition" | "method_signature" | "abstract_method_signature"
        ) {
            if let Some(name) = m.child_by_field_name("name") {
                let h = head(m, m.child_by_field_name("body"), src);
                push(
                    out,
                    name,
                    src,
                    h,
                    ts_member_exposure(m, src),
                    ts_callable(m, src),
                );
            }
        }
    }
    ts_class_fields(body, src)
        .into_iter()
        .filter(|f| ts_member_exposure(f.node, src) != PRIVATE)
        .filter_map(|f| {
            let written = f
                .node
                .child_by_field_name("name")
                .or_else(|| f.node.child_by_field_name("property"))?;
            Some(Field {
                name: f.name.unwrap_or_else(|| text(written, src)).to_string(),
                key: field_key(f.node, src),
                shown: squash(text(f.node, src).trim_end_matches(';')),
                required: f.required,
            })
        })
        .collect()
}

/// A field's key: its tokens, without a trailing `;` or `,` and without
/// the initializer (a default value is not part of the shape).
fn field_key(m: Node, src: &str) -> String {
    let mut parts = Vec::new();
    let mut c = m.walk();
    for ch in m.children(&mut c) {
        if m.child_by_field_name("value") == Some(ch) {
            break;
        }
        if is_comment(ch.kind()) || matches!(ch.kind(), ";" | "," | "=") {
            continue;
        }
        parts.push(tokens(ch, src));
    }
    parts.join(" ")
}

/// Members of an interface body or object type. A plain key is named as
/// the fields check names it (string keys unquoted); any other member with
/// a `name` (a computed key, an index signature's parameter) by that
/// name's text, so a retyped member stays the same member; a member
/// without one (a call or construct signature) by its tokens.
fn ts_fields(body: Node, src: &str) -> Vec<Field> {
    ts_object_members(body, src)
        .into_iter()
        .map(|m| {
            let key = tokens(m.node, src);
            let name = m.name.map(str::to_string).or_else(|| {
                m.node
                    .child_by_field_name("name")
                    .map(|n| text(n, src).to_string())
            });
            Field {
                name: name.unwrap_or_else(|| key.clone()),
                key,
                shown: squash(text(m.node, src).trim_end_matches([';', ','])),
                required: m.required,
            }
        })
        .collect()
}

// ---- Python -------------------------------------------------------------

/// `_name` is private; `__dunder__` is not.
fn py_exposure(name: &str) -> u8 {
    let dunder = name.starts_with("__") && name.ends_with("__") && name.len() > 4;
    u8::from(!name.starts_with('_') || dunder)
}

/// One statement of a module or (`in_class`) of a class body, whose
/// fields the class reads with the shared `py_class_fields`.
fn py_stmt(node: Node, src: &str, in_class: bool, out: &mut Vec<Contract>) {
    match node.kind() {
        "decorated_definition" => {
            if let Some(d) = node.child_by_field_name("definition") {
                py_stmt(d, src, in_class, out);
            }
        }
        "function_definition" => {
            let Some(name) = node.child_by_field_name("name") else {
                return;
            };
            let params = node
                .child_by_field_name("parameters")
                .map_or_else(Vec::new, |ps| {
                    py_param_list(ps)
                        .into_iter()
                        .filter(|p| !is_comment(p.node.kind()))
                        .map(|p| tokens(p.node, src))
                        .collect()
                });
            let ret = node
                .child_by_field_name("return_type")
                .map(|r| tokens(r, src));
            let h = head(node, node.child_by_field_name("body"), src);
            let exposure = py_exposure(text(name, src));
            push(out, name, src, h, exposure, Shape::Callable { params, ret });
        }
        "class_definition" => {
            let Some(name) = node.child_by_field_name("name") else {
                return;
            };
            let body = node.child_by_field_name("body");
            let h = head(node, body, src);
            for s in body.map(named_children).unwrap_or_default() {
                py_stmt(s, src, true, out);
            }
            let fields = body.map_or_else(Vec::new, |b| py_fields(b, src));
            let exposure = py_exposure(text(name, src));
            push(out, name, src, h, exposure, Shape::Fields(fields));
            if let Some(c) = out.last_mut() {
                c.positional = node
                    .child_by_field_name("superclasses")
                    .is_some_and(|bases| {
                        text(bases, src)
                            .split(|ch: char| !ch.is_alphanumeric() && ch != '_')
                            .any(|x| matches!(x, "NamedTuple" | "namedtuple" | "tuple"))
                    });
            }
        }
        "expression_statement" if !in_class => {
            let Some(a) = node.named_child(0).filter(|a| a.kind() == "assignment") else {
                return;
            };
            let Some(left) = a
                .child_by_field_name("left")
                .filter(|l| l.kind() == "identifier")
            else {
                return;
            };
            // A namedtuple factory describes one ordered layout, which
            // callers can unpack without naming any of its components.
            if let Some(call) = a.child_by_field_name("right").filter(|r| {
                r.kind() == "call"
                    && r.child_by_field_name("function")
                        .is_some_and(|f| text(f, src).rsplit('.').next() == Some("namedtuple"))
            }) {
                let layout = Field {
                    name: "".into(),
                    key: tokens(call, src),
                    shown: squash(text(call, src)),
                    required: true,
                };
                push(
                    out,
                    left,
                    src,
                    head(a, Some(call), src),
                    py_exposure(text(left, src)),
                    Shape::Fields(vec![layout]),
                );
                if let Some(c) = out.last_mut() {
                    c.positional = true;
                }
                return;
            }
            let h = head(a, a.child_by_field_name("right"), src);
            push(
                out,
                left,
                src,
                h,
                py_exposure(text(left, src)),
                Shape::Value,
            );
        }
        _ => {}
    }
}

/// The non-private class-level fields of a Python class body.
fn py_fields(body: Node, src: &str) -> Vec<Field> {
    py_class_fields(body, src)
        .into_iter()
        .filter(|f| py_exposure(f.name) != 0)
        .map(|f| Field {
            name: f.name.to_string(),
            key: f.annotation.map_or_else(
                || f.name.to_string(),
                |t| format!("{} : {}", f.name, tokens(t, src)),
            ),
            shown: squash(text(f.node, src)),
            required: f.required,
        })
        .collect()
}

// ---- Go -----------------------------------------------------------------

fn go_exposure(name: &str) -> u8 {
    u8::from(name.chars().next().is_some_and(char::is_uppercase))
}

fn go_top(node: Node, src: &str, out: &mut Vec<Contract>) {
    match node.kind() {
        "function_declaration" | "method_declaration" => {
            let Some(name) = node.child_by_field_name("name") else {
                return;
            };
            let h = head(node, node.child_by_field_name("body"), src);
            let exposure = go_exposure(text(name, src));
            push(out, name, src, h, exposure, go_callable(node, src));
        }
        "type_declaration" => {
            let specs = named_children(node);
            let single = specs.len() == 1;
            for spec in specs {
                let outer = if single { node } else { spec };
                go_type_spec(spec, outer, src, out);
            }
        }
        "const_declaration" | "var_declaration" => {
            let mut specs = named_children(node);
            // `var ( .. )` wraps its specs in a list in some grammar versions.
            if let [only] = specs.as_slice() {
                if only.kind() == "var_spec_list" {
                    specs = named_children(*only);
                }
            }
            for spec in specs {
                let mut c = spec.walk();
                let names: Vec<Node> = spec.children_by_field_name("name", &mut c).collect();
                for name in names {
                    let h = head(spec, spec.child_by_field_name("value"), src);
                    let exposure = go_exposure(text(name, src));
                    push(out, name, src, h, exposure, Shape::Value);
                }
            }
        }
        _ => {}
    }
}

fn go_callable(f: Node, src: &str) -> Shape {
    let mut params = Vec::new();
    if let Some(tp) = f.child_by_field_name("type_parameters") {
        params.push(tokens(tp, src));
    }
    if let Some(ps) = f.child_by_field_name("parameters") {
        params.extend(go_params(ps, src));
    }
    let ret = f.child_by_field_name("result").map(|r| tokens(r, src));
    Shape::Callable { params, ret }
}

/// One entry per parameter: `a, b int` and `a int, b int` read the same.
fn go_params(list: Node, src: &str) -> Vec<String> {
    go_param_list(list)
        .into_iter()
        .map(|p| {
            let ty = p.node.child_by_field_name("type");
            match (p.name, ty) {
                (Some(n), Some(ty)) => format!("{} {}", text(n, src), tokens(ty, src)),
                _ => tokens(p.node, src),
            }
        })
        .collect()
}

fn go_type_spec(spec: Node, outer: Node, src: &str, out: &mut Vec<Contract>) {
    let Some(name) = spec.child_by_field_name("name") else {
        return;
    };
    let exposure = go_exposure(text(name, src));
    let ty = spec.child_by_field_name("type");
    match ty.map(|t| t.kind()) {
        Some("struct_type") if spec.kind() == "type_spec" => {
            let list = ty.and_then(|t| named_children(t).into_iter().next());
            let h = head(outer, list, src);
            let fields = list.map_or_else(Vec::new, |l| go_struct_fields(l, src));
            push(out, name, src, h, exposure, Shape::Fields(fields));
        }
        Some("interface_type") if spec.kind() == "type_spec" => {
            let t = ty.unwrap_or(spec);
            let body_start = named_children(t).into_iter().next();
            let h = head(outer, body_start, src);
            let h = h.strip_suffix(" {").map_or(h.clone(), str::to_string);
            let fields = named_children(t)
                .into_iter()
                .map(|m| Field {
                    name: m
                        .child_by_field_name("name")
                        .map_or_else(|| tokens(m, src), |n| text(n, src).to_string()),
                    key: tokens(m, src),
                    shown: squash(text(m, src)),
                    // Every implementation must have every method.
                    required: true,
                })
                .collect();
            push(out, name, src, h, exposure, Shape::Fields(fields));
        }
        _ => {
            let h = head(outer, None, src);
            push(out, name, src, h, exposure, Shape::Value);
        }
    }
}

/// Fields of a Go struct; none is required (keyed literals may omit any).
/// An embedded field is named after its type, as the fields check names it
/// (`*pkg.T` is `T`).
fn go_struct_fields(list: Node, src: &str) -> Vec<Field> {
    go_struct_members(list, src)
        .into_iter()
        .map(|f| {
            let ty = f.node.child_by_field_name("type").map(|t| tokens(t, src));
            let tag = f.node.child_by_field_name("tag").map(|t| tokens(t, src));
            let rest = [ty.as_deref(), tag.as_deref()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" ");
            match (f.embedded, f.name) {
                (false, Some(n)) => Field {
                    name: n.to_string(),
                    key: format!("{n} {rest}"),
                    shown: format!("{n} {}", squash(&rest)),
                    required: false,
                },
                // The whole member, so `*Base` to `Base` (the `*` is not
                // part of the type node) is a retype.
                (_, name) => Field {
                    name: name.map_or_else(|| ty.unwrap_or_default(), str::to_string),
                    key: tokens(f.node, src),
                    shown: squash(text(f.node, src)),
                    required: false,
                },
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ContractKind::*;

    /// The (entity, kind) pairs `contract_changes` reports.
    fn kinds(path: &str, base: &str, tip: &str) -> Vec<(String, ContractKind)> {
        contract_changes(path, base, tip, None)
            .unwrap_or_else(|e| match e {})
            .into_iter()
            .map(|c| (c.entity, c.kind))
            .collect()
    }

    fn want(pairs: &[(&str, ContractKind)]) -> Vec<(String, ContractKind)> {
        pairs.iter().map(|(n, k)| (n.to_string(), *k)).collect()
    }

    fn one_field_change(path: &str, base: &str, tip: &str) -> ContractChange {
        let got = contract_changes(path, base, tip, None).unwrap_or_else(|e| match e {});
        assert_eq!(got.len(), 1, "{path}: {got:?}");
        assert_eq!(got[0].kind, Fields, "{path}: {got:?}");
        got.into_iter().next().expect("one change")
    }

    #[test]
    fn only_positional_types_widen_on_removed_or_retyped_fields() {
        let py = one_field_change(
            "m.py",
            "@dataclass\nclass User:\n    name: str\n    nickname: str = ''\n",
            "@dataclass\nclass User:\n    name: str\n",
        );
        assert_eq!(py.fields, Some(vec!["nickname".into()]));

        let go = one_field_change(
            "o.go",
            "package o\ntype Order struct {\n\tID int\n\tNote string\n}\n",
            "package o\ntype Order struct {\n\tID int\n\tNote []byte\n}\n",
        );
        assert_eq!(go.fields, Some(vec!["Note".into()]));
        for (path, base, tip) in [
            (
                "m.py",
                "class P(NamedTuple):\n    x: int\n    y: int\n",
                "class P(NamedTuple):\n    x: int\n",
            ),
            (
                "m.py",
                "P = namedtuple('P', 'x y')\n",
                "P = namedtuple('P', 'x')\n",
            ),
            (
                "P.java",
                "public record P(int x, int y) {}\n",
                "public record P(int x) {}\n",
            ),
        ] {
            assert_eq!(one_field_change(path, base, tip).fields, None);
        }
    }

    #[test]
    fn field_changes_name_only_removed_or_retyped_fields() {
        let removed = one_field_change(
            "user.ts",
            "export interface User { id: number; email: string }\n",
            "export interface User { id: number }\n",
        );
        assert_eq!(removed.fields, Some(vec!["email".to_string()]));

        let retyped = one_field_change(
            "user.ts",
            "export interface User { id: number; email: string }\n",
            "export interface User { id: string; email: string }\n",
        );
        assert_eq!(retyped.fields, Some(vec!["id".to_string()]));

        let added_required = one_field_change(
            "user.ts",
            "export interface User { id: number }\n",
            "export interface User { id: number; age: number }\n",
        );
        assert_eq!(added_required.fields, None);

        // Check required-ness before the key: removing `?` changes both.
        let made_required = one_field_change(
            "user.ts",
            "export interface User { name?: string }\n",
            "export interface User { name: string }\n",
        );
        assert_eq!(made_required.fields, None);

        let tuple_removed = one_field_change(
            "lib.rs",
            "pub struct T(pub u8, pub u16);\n",
            "pub struct T(pub u8);\n",
        );
        assert_eq!(tuple_removed.fields, None);

        let quoted_removed = one_field_change(
            "user.ts",
            "export interface User { \"full-name\": string; id: number }\n",
            "export interface User { id: number }\n",
        );
        assert_eq!(quoted_removed.fields, None);

        // Names are sorted and duplicate declarations do not duplicate them.
        let several = one_field_change(
            "user.ts",
            "export interface User { z: number; email: string; email: string; id: number }\n",
            "export interface User { z: string }\n",
        );
        assert_eq!(
            several.fields,
            Some(vec!["email".to_string(), "id".to_string(), "z".to_string()])
        );

        assert_eq!(
            kinds(
                "user.ts",
                "export interface User { id: number }\n",
                "export interface User { id: number; age?: number }\n"
            ),
            want(&[])
        );
        assert_eq!(
            kinds(
                "user.go",
                "package p\n\ntype User struct {\n\tID int\n}\n",
                "package p\n\ntype User struct {\n\tID int\n\tAge int\n}\n"
            ),
            want(&[])
        );
    }

    type Expected = &'static [(&'static str, ContractKind)];

    /// (case, path, base, tip, expected changes)
    type Case = (
        &'static str,
        &'static str,
        &'static str,
        &'static str,
        &'static [(&'static str, ContractKind)],
    );

    const TS: &[Case] = &[
        (
            "param added",
            "a.ts",
            "export function f(a: number): number { return a }\n",
            "export function f(a: number, b: number): number { return a + b }\n",
            &[("f", Params)],
        ),
        (
            "param made required",
            "a.ts",
            "export function f(a: number, b?: number) { return a }\n",
            "export function f(a: number, b: number) { return a }\n",
            &[("f", Params)],
        ),
        (
            "default dropped",
            "a.ts",
            "export function f(a: number, b = 2) { return a }\n",
            "export function f(a: number, b) { return a }\n",
            &[("f", Params)],
        ),
        (
            "param renamed",
            "a.js",
            "export function f(a) { return 1 }\n",
            "export function f(x) { return 1 }\n",
            &[("f", Params)],
        ),
        (
            "param retyped",
            "a.ts",
            "function f(a: number) { return 1 }\n",
            "function f(a: string) { return 1 }\n",
            &[("f", Params)],
        ),
        (
            "arrow return type",
            "a.ts",
            "export const g = (x: number): string => `${x}`;\n",
            "export const g = (x: number): number => x;\n",
            &[("g", ReturnType)],
        ),
        (
            "method return type",
            "a.ts",
            "class C {\n  total(): number {\n    return 1;\n  }\n}\n",
            "class C {\n  total(): bigint {\n    return 1n;\n  }\n}\n",
            &[("C.total", ReturnType)],
        ),
        (
            "interface field added required",
            "a.ts",
            "export interface U {\n  id: string;\n}\n",
            "export interface U {\n  id: string;\n  role: Role;\n}\n",
            &[("U", Fields)],
        ),
        (
            "interface field added optional",
            "a.ts",
            "export interface U {\n  id: string;\n}\n",
            "export interface U {\n  id: string;\n  role?: Role;\n}\n",
            &[],
        ),
        (
            "type field removed",
            "a.ts",
            "export type P = { x: number; y: number };\n",
            "export type P = { x: number };\n",
            &[("P", Fields)],
        ),
        (
            "type field retyped",
            "a.ts",
            "export type P = { x: number };\n",
            "export type P = { x: string };\n",
            &[("P", Fields)],
        ),
        (
            "class field removed",
            "a.ts",
            "export class C {\n  a: number = 1;\n  b: string;\n}\n",
            "export class C {\n  a: number = 1;\n}\n",
            &[("C", Fields)],
        ),
        (
            "class field with initializer added",
            "a.ts",
            "export class C {\n  a: number = 1;\n}\n",
            "export class C {\n  a: number = 1;\n  b = 2;\n}\n",
            &[],
        ),
        (
            "renamed",
            "a.ts",
            "export function computeTotal(items: Item[]): number {\n  let sum = 0;\n  for (const i of items) {\n    sum += i.price * i.qty;\n  }\n  return sum;\n}\n",
            "export function sumItems(items: Item[]): number {\n  let sum = 0;\n  for (const i of items) {\n    sum += i.price * i.qty;\n  }\n  return sum;\n}\n",
            &[("computeTotal", Renamed)],
        ),
        (
            "removed",
            "a.ts",
            "export function a() { return 1 }\n\nexport function gone() { return 'unique body here' }\n",
            "export function a() { return 1 }\n",
            &[("gone", Removed)],
        ),
        (
            "export dropped",
            "a.ts",
            "export function f() { return 1 }\n",
            "function f() { return 1 }\n",
            &[("f", Visibility)],
        ),
        (
            "method made private",
            "a.ts",
            "class C {\n  run(): void {\n    go();\n  }\n}\n",
            "class C {\n  private run(): void {\n    go();\n  }\n}\n",
            &[("C.run", Visibility)],
        ),
        (
            "export added is not a change",
            "a.ts",
            "function f() { return 1 }\n",
            "export function f() { return 1 }\n",
            &[],
        ),
        (
            "body only",
            "a.ts",
            "export function f(a: number): number {\n  return a;\n}\n",
            "export function f(a: number): number {\n  const b = a * 2;\n  return b;\n}\n",
            &[],
        ),
        (
            "comment and formatting only",
            "a.ts",
            "export function f(a: number, b: string): number {\n  return a;\n}\n",
            "/** Doc. */\nexport function f(\n  a: number, // first\n  b:string,\n): number {\n  return a; // same\n}\n",
            &[],
        ),
        (
            "overload removed",
            "a.ts",
            "export function f(a: string): void;\nexport function f(a: number): void;\nexport function f(a: any) {}\n",
            "export function f(a: string): void;\nexport function f(a: any) {}\n",
            &[("f", Params), ("f", ReturnType)],
        ),
        (
            "overloads, body only",
            "a.ts",
            "export function f(a: string): void;\nexport function f(a: any) {}\n",
            "export function f(a: string): void;\nexport function f(a: any) {\n  log(a);\n}\n",
            &[],
        ),
        (
            "all overloads removed",
            "a.ts",
            "export function f(a: string): void;\nexport function f(a: any) {}\n\nexport const k = 1;\n",
            "export const k = 1;\n",
            &[("f", Removed)],
        ),
        (
            "function becomes arrow with another param",
            "a.ts",
            "export function f(a: number) { return a }\n",
            "export const f = (a: number, b: number) => a;\n",
            &[("f", Params)],
        ),
        (
            "export dropped from a value, another removed",
            "a.ts",
            "export const X = 1;\nexport let Y = 2;\n",
            "const X = 1;\n",
            &[("X", Visibility), ("Y", Removed)],
        ),
        (
            "js public field removed, private kept",
            "a.js",
            "class C {\n  x = 1;\n  #y = 2;\n}\n",
            "class C {\n  #y = 2;\n}\n",
            &[("C", Fields)],
        ),
        (
            "added function is not a change",
            "a.ts",
            "export function f() { return 1 }\n",
            "export function f() { return 1 }\n\nexport function g() { return 2 }\n",
            &[],
        ),
        // From `tests/property_contract.rs`.
        (
            "whitespace in a string default",
            "a.ts",
            "function f(a = \"\", b = `x`) {}\n",
            "function f(a = \" \", b = `x `) {}\n",
            &[("f", Params)],
        ),
        (
            "text beside an escape in a string default",
            "a.ts",
            "function f(a = \"a \\n\") {}\n",
            "function f(a = \"a\\n\") {}\n",
            &[("f", Params)],
        ),
        (
            "whitespace in a string literal type",
            "a.ts",
            "interface U { a: \"x\" }\nfunction f(): \"x\" {}\n",
            "interface U { a: \"x \" }\nfunction f(): \"x \" {}\n",
            &[("U", Fields), ("f", ReturnType)],
        ),
        // The comment makes `User` an entity of another kind.
        (
            "comment on a field beside a renamed type",
            "a.ts",
            "interface User {\n  a: number;\n}\n\ninterface Order {\n  a: number;\n}\n",
            "interface User {\n  a: number; // note\n}\n\ninterface Omega {\n  a: number;\n}\n",
            &[("Order", Renamed)],
        ),
        (
            "trailing comma in type parameters",
            "a.ts",
            "function f<T, U>() {}\n",
            "function f<\n  T,\n  U, // last\n>() {}\n",
            &[],
        ),
    ];

    const PY: &[Case] = &[
        (
            "param added",
            "a.py",
            "def f(a):\n    return a\n",
            "def f(a, b):\n    return a\n",
            &[("f", Params)],
        ),
        (
            "default added",
            "a.py",
            "def f(a, b):\n    return a\n",
            "def f(a, b=1):\n    return a\n",
            &[("f", Params)],
        ),
        (
            "method param removed",
            "a.py",
            "class C:\n    def m(self, a, b):\n        return a\n",
            "class C:\n    def m(self, a):\n        return a\n",
            &[("C.m", Params)],
        ),
        (
            "return type",
            "a.py",
            "def f(a) -> int:\n    return a\n",
            "def f(a) -> str:\n    return a\n",
            &[("f", ReturnType)],
        ),
        (
            "dataclass field added required",
            "a.py",
            "@dataclass\nclass P:\n    x: int\n",
            "@dataclass\nclass P:\n    x: int\n    y: int\n",
            &[("P", Fields)],
        ),
        (
            "dataclass field added with default",
            "a.py",
            "@dataclass\nclass P:\n    x: int\n",
            "@dataclass\nclass P:\n    x: int\n    y: int = 0\n",
            &[],
        ),
        (
            "field retyped",
            "a.py",
            "class P:\n    x: int\n",
            "class P:\n    x: str\n",
            &[("P", Fields)],
        ),
        (
            "field removed",
            "a.py",
            "class P:\n    x: int\n    y: int = 0\n",
            "class P:\n    x: int\n",
            &[("P", Fields)],
        ),
        (
            "renamed",
            "a.py",
            "def compute_total(items):\n    total = 0\n    for i in items:\n        total += i.price * i.qty\n    return total\n",
            "def sum_items(items):\n    total = 0\n    for i in items:\n        total += i.price * i.qty\n    return total\n",
            &[("compute_total", Renamed)],
        ),
        (
            "renamed private",
            "a.py",
            "def helper(items):\n    total = 0\n    for i in items:\n        total += i.price * i.qty\n    return total\n",
            "def _helper(items):\n    total = 0\n    for i in items:\n        total += i.price * i.qty\n    return total\n",
            &[("helper", Renamed), ("helper", Visibility)],
        ),
        (
            "removed",
            "a.py",
            "def a():\n    return 1\n\n\ndef gone():\n    return 'unique body'\n",
            "def a():\n    return 1\n",
            &[("gone", Removed)],
        ),
        (
            "body only",
            "a.py",
            "def f(a: int) -> int:\n    return a\n",
            "def f(a: int) -> int:\n    b = a * 2\n    return b\n",
            &[],
        ),
        (
            "comment and formatting only",
            "a.py",
            "def f(a: int, b=1) -> int:\n    return a\n",
            "# Doc.\ndef f(\n    a: int,  # first\n    b = 1,\n) -> int:\n    \"\"\"Doc.\"\"\"\n    return a  # same\n",
            &[],
        ),
        (
            "property setter param added",
            "a.py",
            "class C:\n    @property\n    def x(self):\n        return 1\n\n    @x.setter\n    def x(self, v):\n        pass\n",
            "class C:\n    @property\n    def x(self):\n        return 2\n\n    @x.setter\n    def x(self, v, w):\n        pass\n",
            &[("C.x", Params)],
        ),
        (
            "decorator only",
            "a.py",
            "def f(a):\n    return a\n",
            "@cache\ndef f(a):\n    return a\n",
            &[],
        ),
        // From `tests/property_contract.rs`.
        (
            "whitespace in a string default",
            "a.py",
            "def f(sep=\"\"):\n    pass\n",
            "def f(sep=\" \"):\n    pass\n",
            &[("f", Params)],
        ),
        (
            "text beside an escape in a string default",
            "a.py",
            "def f(end=\"a\\n\"):\n    pass\n",
            "def f(end=\"b\\n\"):\n    pass\n",
            &[("f", Params)],
        ),
        (
            "backslash line breaks",
            "a.py",
            "def f(a: int, b=1) -> int:\n    pass\n",
            "def f( \\\n    a: \\\n    int, \\\n    b=1 \\\n    ) -> int:\n    pass\n",
            &[],
        ),
        (
            "a one-element tuple's comma counts",
            "a.py",
            "def f(a=(1)):\n    pass\n",
            "def f(a=(1,)):\n    pass\n",
            &[("f", Params)],
        ),
    ];

    const GO: &[Case] = &[
        (
            "param added",
            "a.go",
            "package p\n\nfunc F(a int) int {\n\treturn a\n}\n",
            "package p\n\nfunc F(a int, b string) int {\n\treturn a\n}\n",
            &[("F", Params)],
        ),
        (
            "variadic",
            "a.go",
            "package p\n\nfunc F(a int, b []int) int {\n\treturn a\n}\n",
            "package p\n\nfunc F(a int, b ...int) int {\n\treturn a\n}\n",
            &[("F", Params)],
        ),
        (
            "grouped names are the same params",
            "a.go",
            "package p\n\nfunc F(a int, b int) int {\n\treturn a\n}\n",
            "package p\n\nfunc F(a, b int) int {\n\treturn a\n}\n",
            &[],
        ),
        (
            "return type",
            "a.go",
            "package p\n\nfunc F() int {\n\treturn 1\n}\n",
            "package p\n\nfunc F() (int, error) {\n\treturn 1, nil\n}\n",
            &[("F", ReturnType)],
        ),
        (
            "method return type",
            "a.go",
            "package p\n\nfunc (s *S) Get() int {\n\treturn 1\n}\n",
            "package p\n\nfunc (s *S) Get() string {\n\treturn \"\"\n}\n",
            &[("S.Get", ReturnType)],
        ),
        (
            "struct field retyped",
            "a.go",
            "package p\n\ntype S struct {\n\tA int\n\tB string\n}\n",
            "package p\n\ntype S struct {\n\tA int64\n\tB string\n}\n",
            &[("S", Fields)],
        ),
        (
            "struct field removed",
            "a.go",
            "package p\n\ntype S struct {\n\tA int\n\tB string\n}\n",
            "package p\n\ntype S struct {\n\tA int\n}\n",
            &[("S", Fields)],
        ),
        (
            "struct field added",
            "a.go",
            "package p\n\ntype S struct {\n\tA int\n}\n",
            "package p\n\ntype S struct {\n\tA int\n\tB string\n}\n",
            &[],
        ),
        (
            "interface method added",
            "a.go",
            "package p\n\ntype I interface {\n\tGet() int\n}\n",
            "package p\n\ntype I interface {\n\tGet() int\n\tPut(v int)\n}\n",
            &[("I", Fields)],
        ),
        (
            "renamed",
            "a.go",
            "package p\n\nfunc ComputeTotal(items []Item) int {\n\ttotal := 0\n\tfor _, i := range items {\n\t\ttotal += i.Price * i.Qty\n\t}\n\treturn total\n}\n",
            "package p\n\nfunc SumItems(items []Item) int {\n\ttotal := 0\n\tfor _, i := range items {\n\t\ttotal += i.Price * i.Qty\n\t}\n\treturn total\n}\n",
            &[("ComputeTotal", Renamed)],
        ),
        (
            "unexported",
            "a.go",
            "package p\n\nfunc Helper(items []Item) int {\n\ttotal := 0\n\tfor _, i := range items {\n\t\ttotal += i.Price * i.Qty\n\t}\n\treturn total\n}\n",
            "package p\n\nfunc helper(items []Item) int {\n\ttotal := 0\n\tfor _, i := range items {\n\t\ttotal += i.Price * i.Qty\n\t}\n\treturn total\n}\n",
            &[("Helper", Renamed), ("Helper", Visibility)],
        ),
        (
            "removed",
            "a.go",
            "package p\n\nfunc A() int {\n\treturn 1\n}\n\nfunc Gone() string {\n\treturn \"unique body\"\n}\n",
            "package p\n\nfunc A() int {\n\treturn 1\n}\n",
            &[("Gone", Removed)],
        ),
        (
            "grouped type declaration",
            "a.go",
            "package p\n\ntype (\n\tA struct{ X int }\n\tB int\n)\n",
            "package p\n\ntype (\n\tA struct{ X string }\n\tB int\n)\n",
            &[("A", Fields)],
        ),
        (
            "body only",
            "a.go",
            "package p\n\nfunc F(a int) int {\n\treturn a\n}\n",
            "package p\n\nfunc F(a int) int {\n\tb := a * 2\n\treturn b\n}\n",
            &[],
        ),
        (
            "comment and formatting only",
            "a.go",
            "package p\n\nfunc F(a int, b string) int {\n\treturn a\n}\n",
            "package p\n\n// F does it.\nfunc F(a int, /* the b */ b string) int {\n\treturn a // same\n}\n",
            &[],
        ),
        // From `tests/property_contract.rs`.
        (
            "trailing comma in type parameters",
            "a.go",
            "package p\n\nfunc F[T any, U any]() {}\n",
            "package p\n\nfunc F[\n\tT any,\n\tU any,\n]() {}\n",
            &[],
        ),
        (
            "trailing comma in type arguments and results",
            "a.go",
            "package p\n\nfunc F(a P[int, string]) (int, error) {}\n",
            "package p\n\nfunc F(\n\ta P[\n\t\tint,\n\t\tstring,\n\t],\n) (\n\tint,\n\terror,\n) {}\n",
            &[],
        ),
        (
            "whitespace in a field tag",
            "a.go",
            "package p\n\ntype S struct {\n\tA int \"a\\n\"\n}\n",
            "package p\n\ntype S struct {\n\tA int \"b\\n\"\n}\n",
            &[("S", Fields)],
        ),
    ];

    fn run(cases: &[Case]) {
        let mut failed = Vec::new();
        for (name, path, base, tip, expected) in cases {
            let got = kinds(path, base, tip);
            if got != want(expected) {
                failed.push(format!("{path} {name}: got {got:?}, want {expected:?}"));
            }
        }
        assert!(failed.is_empty(), "{}", failed.join("\n"));
    }

    #[test]
    fn typescript_and_javascript() {
        run(TS);
    }

    #[test]
    fn python() {
        run(PY);
    }

    #[test]
    fn go() {
        run(GO);
    }

    /// From `tests/property_contract.rs`: rustfmt's trailing commas.
    #[test]
    fn rust_trailing_commas() {
        let base = "pub fn f<T, U>(a: Map<u8, T>) where T: Clone, U: Copy {}\n";
        let tip = "pub fn f<\n    T,\n    U,\n>(\n    a: Map<\n        u8,\n        T,\n    >,\n)\nwhere\n    T: Clone,\n    U: Copy, // last\n{\n}\n";
        assert_eq!(kinds("a.rs", base, tip), want(&[]));
        let generic = "pub struct S<T, U> where T: Clone { pub a: Map<T, U> }\n";
        let broken = "pub struct S<\n    T,\n    U,\n>\nwhere\n    T: Clone,\n{\n    pub a: Map<\n        T,\n        U,\n    >,\n}\n";
        assert_eq!(kinds("a.rs", generic, broken), want(&[]));
        // `(u8,)` is a tuple, `(u8)` is not.
        let one = "pub fn f(a: (u8)) {}\n";
        let tuple = "pub fn f(a: (u8,)) {}\n";
        assert_eq!(kinds("a.rs", one, tuple), want(&[("f", Params)]));
    }

    #[test]
    fn fixtures() {
        let cases: [(&str, &str, &str, Expected); 5] = [
            (
                "store.ts",
                include_str!("../../tests/fixtures/headsup/base.ts"),
                include_str!("../../tests/fixtures/headsup/tip.ts"),
                &[
                    ("User", Fields),
                    ("Cart.add", Params),
                    ("Cart.total", ReturnType),
                    ("legacyTotal", Removed),
                ],
            ),
            (
                "orders.py",
                include_str!("../../tests/fixtures/headsup/base.py"),
                include_str!("../../tests/fixtures/headsup/tip.py"),
                &[
                    ("refund", Params),
                    ("audit", Renamed),
                    ("audit", Visibility),
                ],
            ),
            (
                "store.go",
                include_str!("../../tests/fixtures/headsup/base.go"),
                include_str!("../../tests/fixtures/headsup/tip.go"),
                &[("Item", Fields)],
            ),
            (
                "store.rs",
                include_str!("../../tests/fixtures/headsup/base.rs"),
                include_str!("../../tests/fixtures/headsup/tip.rs"),
                &[
                    ("Item", Fields),
                    ("Event", Fields),
                    ("Cart.add", Params),
                    ("Cart.total", ReturnType),
                    ("Cart.legacy_total", Removed),
                ],
            ),
            (
                "Cart.java",
                include_str!("../../tests/fixtures/headsup/Base.java"),
                include_str!("../../tests/fixtures/headsup/Tip.java"),
                &[
                    ("Cart", Fields),
                    ("Cart.add", Params),
                    ("Cart.total", ReturnType),
                    ("Cart.clear", Visibility),
                    ("Cart.legacyTotal", Removed),
                ],
            ),
        ];
        for (path, base, tip, expected) in cases {
            assert_eq!(kinds(path, base, tip), want(expected), "{path}");
        }
    }

    #[test]
    fn a_quoted_method_has_a_contract() {
        for name in ["k", "'k'", "\"k\"", "['k']", "\"a-b\""] {
            let base = format!("export class C {{\n  {name}(a: number) {{ return a; }}\n}}\n");
            let tip = base.replace("a: number", "a: number, b: number");
            let got = contract_changes("a.ts", &base, &tip, None).unwrap();
            assert_eq!(got.len(), 1, "{name}: {got:?}");
        }
    }

    #[test]
    fn signatures_are_one_line_and_trimmed() {
        let got = contract_changes(
            "a.ts",
            "export interface U {\n  id: string;\n  name?: string;\n}\n\nexport function f(\n  a: number,\n): number {\n  return a;\n}\n",
            "export interface U {\n  id: number;\n  name?: string;\n}\n\nexport function f(\n  a: number,\n  b: number,\n): number {\n  return a;\n}\n",
            None,
        )
        .unwrap_or_else(|e| match e {});
        let sigs: Vec<(Option<&str>, Option<&str>)> = got
            .iter()
            .map(|c| (c.before.as_deref(), c.after.as_deref()))
            .collect();
        assert_eq!(
            sigs,
            [
                (
                    Some("export interface U { id: string; name?: string }"),
                    Some("export interface U { id: number; name?: string }")
                ),
                (
                    Some("export function f( a: number, ): number"),
                    Some("export function f( a: number, b: number, ): number")
                ),
            ]
        );

        let long: String = (0..60).map(|i| format!("p{i}: number, ")).collect();
        let base = format!("export function f({long}) {{ return 1 }}\n");
        let tip = format!("export function f({long} extra: string) {{ return 1 }}\n");
        let got = contract_changes("a.ts", &base, &tip, None).unwrap_or_else(|e| match e {});
        let after = got[0].after.as_deref().unwrap_or("");
        assert_eq!(after.chars().count(), MAX_SIGNATURE_CHARS);
        assert!(after.ends_with('…'));
        assert!(!after.contains('\n'));
    }

    #[test]
    fn renamed_names_the_new_entity() {
        let body = "(items) {\n  let s = 0;\n  for (const i of items) {\n    s += i.price * i.qty;\n  }\n  return s;\n}\n";
        let got = contract_changes(
            "a.js",
            &format!("export function oldName{body}"),
            &format!("export function newName{body}"),
            None,
        )
        .unwrap_or_else(|e| match e {});
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].entity, "oldName");
        assert_eq!(got[0].new_name.as_deref(), Some("newName"));
        let json = serde_json::to_string(&got[0]).unwrap_or_default();
        assert!(json.contains("\"kind\":\"renamed\""), "{json}");
    }

    #[test]
    fn unsupported_or_unparsable_gives_nothing() {
        let cases: &[(&str, &str, &str, Option<Language>)] = &[
            ("a.txt", "fn a() {}\n", "fn b() {}\n", None),
            ("Makefile", "a:\n\techo\n", "b:\n\techo\n", None),
            // A registered pack with no contract reader.
            (
                "a.toy",
                "def f(a):\n    pass\n",
                "def f():\n    pass\n",
                None,
            ),
            (
                "a.ts",
                "export function f(a) {}\n",
                "export function f( {\n",
                None,
            ),
            (
                "a.ts",
                "export function f( {\n",
                "export function f(a) {}\n",
                None,
            ),
            ("a.py", "def f(a):\n    pass\n", "def f(:\n", None),
            (
                "a.go",
                "package p\nfunc F() {}\n",
                "package p\nfunc F( {\n",
                None,
            ),
            ("a.go", "\u{0}\u{ffff}(((", "]]]", None),
            ("a.ts", "", "", None),
            (
                "a.ts",
                "export function f(a) {}\n",
                "export function f() {}\n",
                Language::from_name("toy"),
            ),
        ];
        for (path, base, tip, lang) in cases {
            let got = contract_changes(path, base, tip, *lang);
            assert_eq!(got, Ok(vec![]), "{path}: {base:?} -> {tip:?}");
        }
        // Too big.
        let big = "x".repeat(MAX_FILE_BYTES + 1);
        assert_eq!(
            contract_changes("a.ts", &big, "export function f() {}\n", None),
            Ok(vec![])
        );
    }

    #[test]
    fn language_overrides_path() {
        let got = kinds_with(
            "no-extension",
            "def f(a):\n    return a\n",
            "def f(a, b):\n    return a\n",
            Some(Language::Python),
        );
        assert_eq!(got, want(&[("f", Params)]));
    }

    fn kinds_with(
        path: &str,
        base: &str,
        tip: &str,
        lang: Option<Language>,
    ) -> Vec<(String, ContractKind)> {
        contract_changes(path, base, tip, lang)
            .unwrap_or_else(|e| match e {})
            .into_iter()
            .map(|c| (c.entity, c.kind))
            .collect()
    }

    /// Deep nesting and odd input never panic (tokens are walked without
    /// recursion).
    #[test]
    fn deep_nesting_does_not_panic() {
        let deep = format!(
            "export function f(a: {}number{}) {{ return 1 }}\n",
            "Array<".repeat(2000),
            ">".repeat(2000)
        );
        let _ = contract_changes(
            "a.ts",
            "export function f(a: number) { return 1 }\n",
            &deep,
            None,
        );
        let _ = contract_changes("a.ts", &deep, &deep.replace("number", "string"), None);
    }

    /// Parameters and fields are read by the merge checks' readers: one
    /// contract entry per entry those readers give, named as they name it.
    #[test]
    fn params_and_fields_come_from_the_check_readers() {
        // (language, source, contract name, params or field names)
        let cases: &[(Language, &str, &str, &[&str])] = &[
            (
                Language::TypeScript,
                "function f(this: T, a: number, /* c */ ...r: number[]) {}\n",
                "f",
                &["this : T", "a : number", "... r : number [ ]"],
            ),
            (
                Language::Python,
                "def f(a, /, b=1, *, c, **kw):\n    pass\n",
                "f",
                &["a", "/", "b = 1", "*", "c", "** kw"],
            ),
            (
                Language::Go,
                "package p\n\nfunc f(a, b int, xs ...string) {}\n",
                "f",
                &["a int", "b int", "xs ... string"],
            ),
            (
                Language::TypeScript,
                "interface U { \"full-name\": string; [k: string]: unknown }\n",
                "U",
                &["full-name", "k"],
            ),
            (
                Language::Go,
                "package p\n\ntype S struct {\n\tA, B int\n\t*pkg.Base\n}\n",
                "S",
                &["A", "B", "Base"],
            ),
            // Class fields: string keys unquoted as in an interface, a
            // computed key by its text, private and method members left out.
            (
                Language::TypeScript,
                "class C {\n  a: number;\n  // c\n  \"full-name\"?: string;\n  [k] = 1;\n  private p = 1;\n  #q = 2;\n  m(): void {}\n  static s = 3;\n}\n",
                "C",
                &["a", "full-name", "[k]", "s"],
            ),
            (
                Language::JavaScript,
                "class C {\n  a = 1;\n  'b' = 2;\n  #c = 3;\n}\n",
                "C",
                &["a", "b"],
            ),
            (
                Language::Python,
                "class P:\n    x: int\n    # c\n    y = 1\n    a, b = 1, 2\n    self.z = 3\n    _h: int\n    __slots__ = ()\n\n    def m(self):\n        pass\n",
                "P",
                &["x", "y", "__slots__"],
            ),
        ];
        for (lang, src, name, want) in cases {
            let fam = family(*lang).expect("read");
            let parsed = parse_with_tree(*lang, src).expect("parses");
            let contracts = collect(fam, parsed.tree.root_node(), src);
            let c = contracts.iter().find(|c| c.name == *name).expect(name);
            let got: Vec<String> = match &c.shape {
                Shape::Callable { params, .. } => params.clone(),
                Shape::Fields(fields) => fields.iter().map(|f| f.name.clone()).collect(),
                Shape::Value => vec![],
            };
            assert_eq!(got, *want, "{src}");
        }
        // An embedded type from another package is the same field (named
        // `Base`, as the fields check names it), retyped.
        let base = "package p\n\ntype S struct {\n\t*a.Base\n\tA int\n}\n";
        let tip = "package p\n\ntype S struct {\n\t*b.Base\n\tA int\n}\n";
        assert_eq!(kinds("s.go", base, tip), want(&[("S", Fields)]));
        let same = "package p\n\ntype S struct {\n\t*a.Base // kept\n\tA int\n}\n";
        assert_eq!(kinds("s.go", base, same), want(&[]));
        // An embedded field changed from pointer to value (or back) is a
        // fields change: promoted pointer-receiver methods and nil checks
        // differ. A tag change on it is one too.
        let ptr = "package p\n\ntype S struct {\n\t*Base\n\tA int\n}\n";
        let val = "package p\n\ntype S struct {\n\tBase\n\tA int\n}\n";
        assert_eq!(kinds("s.go", ptr, val), want(&[("S", Fields)]));
        assert_eq!(kinds("s.go", val, ptr), want(&[("S", Fields)]));
        let qval = "package p\n\ntype S struct {\n\ta.Base\n\tA int\n}\n";
        assert_eq!(kinds("s.go", base, qval), want(&[("S", Fields)]));
        let tagged = "package p\n\ntype S struct {\n\t*Base `json:\"b\"`\n\tA int\n}\n";
        assert_eq!(kinds("s.go", ptr, tagged), want(&[("S", Fields)]));
        let spaced = "package p\n\ntype S struct {\n\t* Base /* kept */\n\tA int\n}\n";
        assert_eq!(kinds("s.go", ptr, spaced), want(&[]));
        // A computed key keeps its name when retyped.
        let base = "interface I { [Symbol.iterator]: number }\n";
        let fields = |src: &str| {
            let parsed = parse_with_tree(Language::TypeScript, src).expect("parses");
            let contracts = collect(Family::Ts, parsed.tree.root_node(), src);
            match &contracts.iter().find(|c| c.name == "I").expect("I").shape {
                Shape::Fields(f) => f.iter().map(|f| f.name.clone()).collect::<Vec<_>>(),
                _ => vec![],
            }
        };
        assert_eq!(fields(base), ["[Symbol.iterator]"]);
        assert_eq!(
            fields(&base.replace("number", "string")),
            ["[Symbol.iterator]"]
        );
        // A class field keeps its name and required-ness through the
        // shared reader: a default added is no change, retyping a field
        // is, and so is a required field added or one made required.
        let base = "export class C {\n  a: number;\n  b?: string;\n}\n";
        for (tip, want_fields) in [
            (
                "export class C {\n  a: number = 1;\n  b?: string;\n}\n",
                false,
            ),
            ("export class C {\n  a: string;\n  b?: string;\n}\n", true),
            ("export class C {\n  a: number;\n  b: string;\n}\n", true),
            (
                "export class C {\n  a: number;\n  b?: string;\n  c = 1;\n}\n",
                false,
            ),
            (
                "export class C {\n  a: number;\n  b?: string;\n  c: number;\n}\n",
                true,
            ),
        ] {
            let w = if want_fields {
                want(&[("C", Fields)])
            } else {
                want(&[])
            };
            assert_eq!(kinds("c.ts", base, tip), w, "{tip}");
        }
        let base = "class P:\n    x: int\n    y: int = 0\n";
        for (tip, want_fields) in [
            ("class P:\n    x: int\n    y: int = 1\n", false),
            ("class P:\n    x: int\n    y: str = 0\n", true),
            ("class P:\n    x: int\n    y: int\n", true),
            ("class P:\n    x: int\n    y: int = 0\n    _z: int\n", false),
        ] {
            let w = if want_fields {
                want(&[("P", Fields)])
            } else {
                want(&[])
            };
            assert_eq!(kinds("p.py", base, tip), w, "{tip}");
        }
    }
}
