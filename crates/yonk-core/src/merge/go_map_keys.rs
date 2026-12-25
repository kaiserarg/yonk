//! Go map entries whose different keys hold one value (bead yonk-ww9aa).
//!
//! ```go
//! type M map[string]int
//! var A, B = "x", "x"
//! var m = M{A: 5, B: 6}
//! ```
//!
//! If ours adds `A: 5` and theirs `B: 6`, the merged map holds one entry and
//! the other is lost without an error. The unit alone can't show it: whether
//! `M` is a map or a struct, and what `A` and `B` hold, is declared elsewhere
//! in the file. [`clashing`] looks there, and names the units to conflict:
//!
//! - two added keys that resolve to one value or one variable, wherever they
//!   stand (git merges them clean when they are apart);
//! - two added keys that may be equal, only where git's line merge conflicts
//!   and the key merge (`object_keys`) would have resolved it.
//!
//! A literal of a struct type declared in the file is left alone: its keys
//! are field names. Known limits: a map type and keys all declared in other
//! files; literals inside another literal or a function, except a map
//! returned from a function literal that is a call's sole argument
//! (`object_keys::go_value`); and variables assigned again at run time.

use super::{object_keys, slice};
use crate::line;
use crate::matching::{EntityChange, Sources};
use crate::parse::{named_children, parse_with_tree, Parsed};
use crate::{Entity, EntityKind, Language};
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// How many names a type or a key is followed through.
const MAX_HOPS: usize = 8;

/// Indices into `changes` of the Go literals to which the sides add keys
/// that are, or may be, one key.
pub(super) fn clashing(
    lang: Language,
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    src: Sources,
    parsed: [&Parsed; 3],
    opts: &line::MergeOptions,
) -> HashSet<usize> {
    let mut out = HashSet::new();
    if lang != Language::Go {
        return out;
    }
    // The files' declarations, read once a literal needs them.
    let mut files = None;
    for (i, c) in changes.iter().enumerate() {
        if c.kind != EntityKind::Constant {
            continue;
        }
        let (Some(Some(b)), Some(Some(o)), Some(Some(t))) = (
            slice(src.base, units[0], c.base),
            slice(src.ours, units[1], c.ours.index),
            slice(src.theirs, units[2], c.theirs.index),
        ) else {
            continue;
        };
        if o == b || t == b || o == t {
            continue;
        }
        let files = files.get_or_insert_with(|| {
            let [pb, po, pt] = parsed;
            [
                File::read(pb, src.base),
                File::read(po, src.ours),
                File::read(pt, src.theirs),
            ]
        });
        if unit_clashes([b, o, t], files, opts) == Some(true) {
            out.insert(i);
        }
    }
    out
}

/// Whether the sides of one unit add clashing keys; `None` when a version
/// holds no keyed literal.
fn unit_clashes(units: [&str; 3], files: &[File; 3], opts: &line::MergeOptions) -> Option<bool> {
    let [b, o, t] = units;
    let base = entries(b)?;
    let ours = entries(o)?;
    let theirs = entries(t)?;
    let types = [&base.ty, &ours.ty, &theirs.ty];
    let is = |want: Type| {
        types
            .iter()
            .any(|&ty| files.iter().any(|f| f.resolve_type(ty) == want))
    };
    let map = is(Type::Map);
    if !map && is(Type::Struct) {
        return Some(false);
    }
    let [_, of, tf] = files;
    // A key the other side has too is not brought together by the merge.
    let added = |side: &Literal, other: &Literal| -> Vec<Key> {
        side.keys
            .iter()
            .filter(|k| !base.has(k) && !other.has(k))
            .cloned()
            .collect()
    };
    let (oa, ta) = (added(&ours, &theirs), added(&theirs, &ours));
    let oe: Vec<End> = oa.iter().map(|k| of.end(k)).collect();
    let te: Vec<End> = ta.iter().map(|k| tf.end(k)).collect();
    if oe.iter().any(|end| te.contains(end)) {
        return Some(true);
    }
    let declared = |f: &File, k: &Key| f.names.contains_key(k.text.as_str());
    let undecided = oa.iter().any(|x| {
        ta.iter()
            .any(|y| !(of.fixed(x) && tf.fixed(y)) && (map || (declared(of, x) && declared(tf, y))))
    });
    // Never a conflict git's line merge would not have.
    Some(
        undecided
            && !super::line_merge(b, o, t, opts).is_clean()
            && matches!(
                object_keys::merge(Language::Go, b, o, t, opts),
                Some((_, 0))
            ),
    )
}

/// Whether the names `keys` of `literal`, a `var x = T{...}`, are field names
/// as far as the files show. It is not only when `T` is seen to be a map, but
/// whenever that is in doubt:
///
/// - `T` is written out and no struct, or is declared as anything else than a
///   struct, in a file or in one of `units`, the code around the literal;
/// - `T` is declared in another file, and one of `keys` is a package-level
///   variable or constant in this one.
pub(super) fn keys_are_fields(
    literal: &str,
    keys: &HashSet<&str>,
    units: [(&Parsed, &str); 3],
    files: [&str; 3],
) -> Option<bool> {
    let (parsed, src, _) = object_keys::go_parse(literal)?;
    let (body, _) = object_keys::go_value(parsed.tree.root_node())?;
    let ty = body.parent()?.child_by_field_name("type")?;
    let plain = match ty.kind() {
        "generic_type" => ty.child_by_field_name("type").unwrap_or(ty),
        _ => ty,
    };
    let ty = TypeRef::of(ty, &src);
    match &ty {
        TypeRef::Struct => return Some(true),
        TypeRef::Map => return Some(false),
        TypeRef::Other if plain.kind() != "qualified_type" => return Some(false),
        TypeRef::Name(name) if units.iter().any(|(p, src)| hides(p, src, name)) => {
            return Some(false)
        }
        TypeRef::Name(_) | TypeRef::Other => {}
    }
    let mut structs = 0;
    let mut declared = false;
    for text in files {
        let parsed = parse_with_tree(Language::Go, text).ok()?;
        let file = File::read(&parsed, text);
        match &ty {
            _ if file.resolve_type(&ty) == Type::Struct => structs += 1,
            TypeRef::Name(name) if file.types.contains_key(name.as_str()) => return Some(false),
            _ => {}
        }
        declared |= keys.iter().any(|k| file.names.contains_key(k));
    }
    Some(structs == files.len() || !declared)
}

/// Whether a unit has a type parameter `name`, or declares `name` inside it as
/// anything but a struct.
fn hides(unit: &Parsed, src: &str, name: &str) -> bool {
    let mut todo = vec![unit.tree.root_node()];
    while let Some(node) = todo.pop() {
        let names_it = || {
            let mut cursor = node.walk();
            let found = node
                .children_by_field_name("name", &mut cursor)
                .any(|n| src.get(n.byte_range()) == Some(name));
            found
        };
        let hidden = match node.kind() {
            "type_parameter_declaration" => names_it(),
            "type_spec" | "type_alias" => {
                names_it()
                    && node
                        .child_by_field_name("type")
                        .map_or(true, |ty| TypeRef::of(ty, src) != TypeRef::Struct)
            }
            _ => false,
        };
        if hidden {
            return true;
        }
        todo.extend(named_children(node));
    }
    false
}

/// A key as written: its node kind and text.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Key {
    kind: &'static str,
    text: String,
}

/// The type and the keys of the literal a unit assigns.
struct Literal {
    ty: TypeRef,
    keys: Vec<Key>,
}

impl Literal {
    fn has(&self, key: &Key) -> bool {
        self.keys.iter().any(|k| k.text == key.text)
    }
}

/// Unlike `object_keys::literal`, reads maps keyed by names and literals
/// with comments too.
fn entries(unit: &str) -> Option<Literal> {
    // The tree's ranges index `src`, which isn't `unit` for a group's spec.
    let (parsed, src, _) = object_keys::go_parse(unit)?;
    let (body, _) = object_keys::go_value(parsed.tree.root_node())?;
    let ty = TypeRef::of(body.parent()?.child_by_field_name("type")?, &src);
    let mut keys = Vec::new();
    for entry in named_children(body) {
        if entry.kind() != "keyed_element" {
            continue;
        }
        let key = entry.child_by_field_name("key")?;
        let key = key.named_child(0).unwrap_or(key);
        keys.push(Key {
            kind: key.kind(),
            text: src.get(key.byte_range())?.to_owned(),
        });
    }
    Some(Literal { ty, keys })
}

/// What a type expression says on its own.
#[derive(Debug, Clone, PartialEq, Eq)]
enum TypeRef {
    Map,
    Struct,
    Name(String),
    Other,
}

impl TypeRef {
    fn of(node: Node, src: &str) -> Self {
        let node = match node.kind() {
            "generic_type" => node.child_by_field_name("type").unwrap_or(node),
            _ => node,
        };
        match node.kind() {
            "map_type" => Self::Map,
            "struct_type" => Self::Struct,
            "type_identifier" => src
                .get(node.byte_range())
                .map_or(Self::Other, |s| Self::Name(s.to_owned())),
            _ => Self::Other,
        }
    }
}

/// What a type is once its names are followed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Type {
    Map,
    Struct,
    /// Another kind of type, or one declared in another file.
    Unknown,
}

/// Where a key leads. Equal ends mean equal keys.
#[derive(Debug, PartialEq, Eq)]
enum End {
    /// A string's content.
    Text(String),
    /// Another basic literal, or a string with escapes, as written.
    Raw(String),
    /// The last name reached: its value is not known here.
    Name(String),
}

/// A package-level `var` or `const` name.
struct Declared<'a> {
    constant: bool,
    value: Option<Node<'a>>,
}

/// The package-level declarations of one version of the file.
struct File<'a> {
    src: &'a str,
    names: HashMap<&'a str, Declared<'a>>,
    types: HashMap<&'a str, TypeRef>,
}

impl<'a> File<'a> {
    fn read(parsed: &'a Parsed, src: &'a str) -> Self {
        let mut file = Self {
            src,
            names: HashMap::new(),
            types: HashMap::new(),
        };
        for decl in named_children(parsed.tree.root_node()) {
            if !matches!(
                decl.kind(),
                "var_declaration" | "const_declaration" | "type_declaration"
            ) {
                continue;
            }
            for spec in named_children(decl) {
                if spec.kind() == "var_spec_list" {
                    for spec in named_children(spec) {
                        file.add(spec);
                    }
                } else {
                    file.add(spec);
                }
            }
        }
        file
    }

    fn add(&mut self, spec: Node<'a>) {
        let src = self.src;
        match spec.kind() {
            "type_spec" | "type_alias" => {
                let name = spec.child_by_field_name("name");
                let name = name.and_then(|n| src.get(n.byte_range()));
                if let (Some(name), Some(ty)) = (name, spec.child_by_field_name("type")) {
                    self.types.insert(name, TypeRef::of(ty, src));
                }
            }
            "var_spec" | "const_spec" => {
                let mut cursor = spec.walk();
                // The field covers the commas between the names too.
                let names: Vec<_> = spec
                    .children_by_field_name("name", &mut cursor)
                    .filter(|n| n.kind() == "identifier")
                    .collect();
                let values: Vec<_> = spec
                    .child_by_field_name("value")
                    .map(named_children)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|n| n.kind() != "comment")
                    .collect();
                let paired = names.len() == values.len();
                for (i, name) in names.iter().enumerate() {
                    if let Some(name) = src.get(name.byte_range()) {
                        let declared = Declared {
                            constant: spec.kind() == "const_spec",
                            value: values.get(i).copied().filter(|_| paired),
                        };
                        self.names.insert(name, declared);
                    }
                }
            }
            _ => {}
        }
    }

    fn resolve_type(&self, ty: &TypeRef) -> Type {
        let mut ty = ty;
        for _ in 0..=MAX_HOPS {
            match ty {
                TypeRef::Map => return Type::Map,
                TypeRef::Struct => return Type::Struct,
                TypeRef::Other => return Type::Unknown,
                TypeRef::Name(name) => match self.types.get(name.as_str()) {
                    Some(next) => ty = next,
                    None => return Type::Unknown,
                },
            }
        }
        Type::Unknown
    }

    /// Whether `key` can't change at run time: a basic literal or a constant
    /// declared in the file.
    fn fixed(&self, key: &Key) -> bool {
        literal_end(key.kind, &key.text).is_some()
            || self
                .names
                .get(key.text.as_str())
                .is_some_and(|d| d.constant)
    }

    /// Follow `key` through the initialisers in the file. A name set to
    /// anything but a literal or another name is an end itself, so two
    /// `errors.New("x")` never count as equal.
    fn end(&self, key: &Key) -> End {
        if let Some(end) = literal_end(key.kind, &key.text) {
            return end;
        }
        let mut name = key.text.as_str();
        let mut seen = HashSet::from([name]);
        for _ in 0..MAX_HOPS {
            let Some(value) = self.names.get(name).and_then(|d| d.value) else {
                break;
            };
            let Some(text) = self.src.get(value.byte_range()) else {
                break;
            };
            if let Some(end) = literal_end(value.kind(), text) {
                return end;
            }
            // `iota` differs from line to line.
            if !matches!(value.kind(), "identifier") || text == "iota" || !seen.insert(text) {
                break;
            }
            name = text;
        }
        End::Name(name.to_owned())
    }
}

/// The end a basic literal is, `None` for any other expression.
fn literal_end(kind: &str, text: &str) -> Option<End> {
    let quoted = |q: char| text.strip_prefix(q).and_then(|s| s.strip_suffix(q));
    match kind {
        "interpreted_string_literal" => Some(match quoted('"') {
            Some(s) if !s.contains('\\') => End::Text(s.to_owned()),
            _ => End::Raw(text.to_owned()),
        }),
        "raw_string_literal" => Some(match quoted('`') {
            Some(s) => End::Text(s.to_owned()),
            None => End::Raw(text.to_owned()),
        }),
        "int_literal" | "float_literal" | "imaginary_literal" | "rune_literal" | "true"
        | "false" | "nil" => Some(End::Raw(text.to_owned())),
        _ => None,
    }
}
