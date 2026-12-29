//! A new `$ref: '#/components/schemas/K'` in an OpenAPI file after the other
//! side renamed or removed `K` (bead yonk-1lp83.225), and a new
//! `security: [{key: []}]` after it renamed or removed the security scheme
//! `key` (bead yonk-1lp83.383).
//!
//! One side renames the schema `K`, the other adds an endpoint that refers to
//! it. The two edits don't touch, so the merge is clean, but the `$ref` leads
//! nowhere and tools reject the file. Each lost target is one
//! [`FindingKind::BrokenReference`] with its name as the symbol, however many
//! new `$ref`s lead to it.
//!
//! The files are YAML and JSON with a top-level `openapi` or `swagger`
//! version 2 or 3. A `$ref` counts if it starts with `#/` and one side has
//! more of it than base. Its target, any place in the file (`~1` and `~0` are
//! `/` and `~`), must exist in base and on that side, and be missing on the
//! other side and in the merged file. The side that lost the target must not
//! mention it any more, or it was broken before the merge.
//!
//! A name in a `security` list, at the top or in an operation (also of a
//! webhook or a callback), refers to an entry of `components.securitySchemes`,
//! or `securityDefinitions` in version 2. One side must have more uses of the
//! name than base; the scheme must exist and be lost as above, and the side
//! that lost it must not use or mention it any more. Each lost scheme is one
//! finding.
//!
//! Whatever can't be read with certainty gives no finding. All four versions
//! must parse; for YAML, the structural reader (`structured/yaml.rs`) must
//! accept them too. Still missed:
//!
//! - a `$ref` to or from another file, and other kinds of reference
//!   (`discriminator.mapping`, `operationRef`);
//! - a target with `%` escapes, inside a list, or below a `$ref` or `$id`;
//! - a `$ref` in a flow map with more keys (`{ $ref: "..", x: 1 }`), in a map
//!   with `$id`, or below a key that may hold plain data (`example`,
//!   `examples`, `enum`, `const`, `x-*`, and `default` except in
//!   `responses`), also where such a key is the name of a schema, property or
//!   header;
//! - a `$ref` that was only moved, and a target that was lost by inserting
//!   lines alone;
//! - a `security` requirement that was only moved, is in a flow map with
//!   several keys or over several lines (also when the whole operation is a
//!   flow map), or is inside `x-*` or `additionalOperations`, and a scheme in
//!   another file;
//! - any YAML file with an anchor, a quoted string over several lines or
//!   another construct the structural reader refuses, such as an unquoted
//!   `**bold**` at the start of a line.

use super::{
    has_extension, is_yaml_block_header, is_yaml_path, yaml_quoted, yaml_split_key,
    yaml_uncommented, FileVersions, Finding, FindingKind, MergeSide, RepoFiles, BASE,
    MAX_FILE_BYTES,
};
use crate::structured::{yaml, Structured};
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;

/// The merged text among [`versions`].
const MERGED: usize = 3;

/// The deepest nesting read from YAML; `serde_json` has the same limit.
const MAX_DEPTH: usize = 128;

/// The operations of a path item.
const METHODS: [&str; 9] = [
    "get", "put", "post", "delete", "options", "head", "patch", "trace", "query",
];

/// Push a finding onto `out` for each target in an OpenAPI file that one side
/// renamed or removed while the other side added a `$ref` to it, and for each
/// security scheme that the other side added a requirement for.
pub(super) fn run(files: &[FileVersions], _repo: Option<&dyn RepoFiles>, out: &mut Vec<Finding>) {
    for f in files {
        let (removers, scheme_removers) = (removers(f), scheme_removers(f));
        if removers.is_empty() && scheme_removers.is_empty() {
            continue;
        }
        let file = File::new(f);
        let mut found = Vec::new();
        for side in removers {
            found.extend(check_side(&file, side).unwrap_or_default());
        }
        for side in scheme_removers {
            found.extend(check_schemes(&file, side).unwrap_or_default());
        }
        // The strict reader costs a parse, so it runs only for a file with
        // something to report.
        if !found.is_empty() && (!file.yaml || versions(f).into_iter().all(is_readable)) {
            out.append(&mut found);
        }
    }
}

fn versions<'a>(f: &FileVersions<'a>) -> [&'a str; 4] {
    [f.base, f.ours, f.theirs, f.merged]
}

fn both_changed(f: &FileVersions) -> bool {
    versions(f)
        .iter()
        .all(|t| !t.is_empty() && t.len() <= MAX_FILE_BYTES)
        && f.ours != f.base
        && f.theirs != f.base
        && f.ours != f.theirs
}

/// Whether `f` may be an OpenAPI file that both sides changed.
fn is_candidate(f: &FileVersions) -> bool {
    let is_openapi = |t: &str| t.contains("openapi") || t.contains("swagger");
    (is_yaml_path(f.path) || has_extension(f.path, &["json"]))
        && both_changed(f)
        && versions(f).into_iter().all(is_openapi)
}

/// The sides that may have lost the target of a `$ref` the other side added,
/// by the text alone: nothing is parsed for a file without any.
fn removers(f: &FileVersions) -> Vec<MergeSide> {
    if !is_candidate(f) {
        return Vec::new();
    }
    let texts = versions(f);
    let mut sides = vec![MergeSide::Ours, MergeSide::Theirs];
    sides.retain(|side| {
        adds_line(f.base, texts[side.other().version()], |l| {
            l.contains("$ref")
        }) && drops_line(f.base, texts[side.version()])
    });
    sides
}

/// The sides that may have lost a security scheme the other side added a
/// requirement for, by the text alone like [`removers`].
fn scheme_removers(f: &FileVersions) -> Vec<MergeSide> {
    if !is_candidate(f) {
        return Vec::new();
    }
    let base = scheme_keys(f.base);
    if base.is_empty() {
        return Vec::new();
    }
    let texts = versions(f);
    let mut sides = vec![MergeSide::Ours, MergeSide::Theirs];
    sides.retain(|side| {
        let kept = scheme_keys(texts[side.version()]);
        let lost: HashSet<&str> = base.difference(&kept).copied().collect();
        !lost.is_empty()
            && adds_line(f.base, texts[side.other().version()], |l| {
                keys(l).any(|key| lost.contains(key))
            })
    });
    sides
}

/// The keys on a line of YAML or JSON whose value is a collection or is not
/// on that line: `key` in `- key: []`, `[{key: []}]`, `"key": [` and `key:`.
fn keys(line: &str) -> impl Iterator<Item = &str> {
    line.split(['{', '[', ',']).filter_map(|piece| {
        let mut piece = piece.trim_start();
        while let Some(item) = piece.strip_prefix("- ") {
            piece = item.trim_start();
        }
        let (key, value) = yaml_split_key(piece);
        key.filter(|_| yaml_uncommented(value).is_empty())
            .map(str::trim_end)
    })
}

/// The [`keys`] of the map of security schemes, at any depth.
fn scheme_keys(text: &str) -> HashSet<&str> {
    let is_map = |l: &str| {
        (l.contains("securitySchemes") || l.contains("securityDefinitions"))
            && keys(l).any(|k| matches!(k, "securitySchemes" | "securityDefinitions"))
    };
    let column = |l: &str| l.len() - l.trim_start().len();
    let mut lines = text
        .lines()
        .filter(|l| !l.trim_start().is_empty() && !l.trim_start().starts_with('#'))
        .skip_while(|l| !is_map(l));
    let Some(first) = lines.next() else {
        return HashSet::new();
    };
    let below = lines.take_while(|l| column(l) > column(first));
    std::iter::once(first).chain(below).flat_map(keys).collect()
}

/// Whether `text` has more of some line that `counts` than `base`.
fn adds_line(base: &str, text: &str, counts: impl Fn(&str) -> bool) -> bool {
    let matching = |t| str::lines(t).map(str::trim).filter(|l| counts(l));
    let mut left: HashMap<&str, usize> = HashMap::new();
    for line in matching(base) {
        *left.entry(line).or_default() += 1;
    }
    let mut lines = matching(text);
    lines.any(|line| match left.get_mut(line) {
        Some(n) if *n > 0 => {
            *n -= 1;
            false
        }
        _ => true,
    })
}

/// Whether `text` is more than `base` with lines inserted.
fn drops_line(base: &str, text: &str) -> bool {
    let mut lines = text.lines();
    !base.lines().all(|line| lines.any(|l| l == line))
}

/// Whether `text` is in the subset of YAML that the structural merge reads:
/// no anchors, duplicate keys, tabs or conflict markers.
fn is_readable(text: &str) -> bool {
    let text = match text.ends_with('\n') {
        true => Cow::Borrowed(text),
        false => Cow::Owned(format!("{text}\n")),
    };
    matches!(yaml::merge(&text, &text, &text), Structured::Clean(_))
}

/// One file, each version of which is parsed at most once, when needed.
struct File<'a> {
    path: &'a str,
    yaml: bool,
    texts: [&'a str; 4],
    roots: [OnceCell<Option<Node>>; 4],
}

impl<'a> File<'a> {
    fn new(f: &FileVersions<'a>) -> Self {
        Self {
            path: f.path,
            yaml: is_yaml_path(f.path),
            texts: versions(f),
            roots: Default::default(),
        }
    }

    /// The document of a version; `None` if it can't be read with certainty
    /// or is not an OpenAPI document.
    fn root(&self, version: usize) -> Option<&Node> {
        let text = self.texts.get(version)?;
        let parse = || {
            let root = match self.yaml {
                true => node(&lines(text)?, 0)?,
                false => serde_json::from_str(text).ok()?,
            };
            is_openapi(&root).then_some(root)
        };
        self.roots.get(version)?.get_or_init(parse).as_ref()
    }
}

fn is_openapi(root: &Node) -> bool {
    let version = root.get("openapi").or_else(|| root.get("swagger"));
    matches!(version, Some(Node::Text(v)) if v.starts_with(['2', '3']))
}

/// The targets that `remover` lost and the other side added a `$ref` to.
fn check_side(file: &File, remover: MergeSide) -> Option<Vec<Finding>> {
    let base = file.root(BASE)?;
    let removing = file.root(remover.version())?;
    if !loses_key(base, removing) {
        return None;
    }
    let adding = file.root(remover.other().version())?;
    let merged = file.root(MERGED)?;

    let [before, left, added, now] = [base, removing, adding, merged].map(refs);
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    for (pointer, places) in &added {
        let old = before.get(pointer).map_or(&[][..], Vec::as_slice);
        if places.len() <= old.len() || !now.contains_key(pointer) {
            continue;
        }
        let Some(path) = segments(pointer) else {
            continue;
        };
        let Target::Missing(kept) = resolve(removing, &path) else {
            continue;
        };
        if resolve(base, &path) != Target::Exists
            || resolve(adding, &path) != Target::Exists
            || !matches!(resolve(merged, &path), Target::Missing(_))
        {
            continue;
        }
        // The shortest part of the pointer that leads nowhere.
        let lost = path.get(..=kept)?;
        let raw: Vec<&str> = pointer.split('/').take(kept + 2).collect();
        let raw = raw.join("/");
        let is_left = |p: &String| segments(p).is_some_and(|p| p.starts_with(lost));
        if left.keys().any(is_left) || mentions(file.texts[remover.version()], &raw) {
            continue; // that side was broken already
        }
        if !seen.insert(raw.clone()) {
            continue;
        }
        let place = places.iter().find(|p| !old.contains(p));
        let place = place.or(places.first())?;
        let change = match renamed_to(base, removing, lost) {
            Some(new) => format!("renamed `{}` to `{}`", printable(&raw), printable(new)),
            None => format!("removed `{}`", printable(&raw)),
        };
        let target = match raw == *pointer {
            true => "it".to_string(),
            false => format!("`{}`", printable(pointer)),
        };
        found.push(Finding {
            path: Some(file.path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: printable(lost.last()?),
            side: Some(remover),
            message: format!(
                "{} {change}, but {} added a `$ref` to {target} at `{}`",
                remover.name(),
                remover.other().name(),
                printable(place),
            ),
        });
    }
    Some(found)
}

/// The security schemes that `remover` lost and the other side added a
/// requirement for.
fn check_schemes(file: &File, remover: MergeSide) -> Option<Vec<Finding>> {
    let base = file.root(BASE)?;
    let removing = file.root(remover.version())?;
    let at = scheme_path(base)?;
    let parent: Vec<String> = at.iter().map(|key| key.to_string()).collect();
    let path = |name: &str| [&parent[..], &[name.to_string()]].concat();
    let is_lost = |name: &&String| matches!(resolve(removing, &path(name)), Target::Missing(_));
    let schemes = base.at(&parent)?.map()?;
    let lost: Vec<&String> = schemes.keys().filter(is_lost).collect();
    if lost.is_empty() || scheme_path(removing) != Some(at) {
        return None;
    }
    let adding = file.root(remover.other().version())?;
    let merged = file.root(MERGED)?;
    if scheme_path(adding) != Some(at) || scheme_path(merged) != Some(at) {
        return None;
    }

    let [before, left, added, now] = [base, removing, adding, merged].map(Uses::of);
    let mut found = Vec::new();
    for name in lost {
        let old = before.places.get(name).map_or(&[][..], Vec::as_slice);
        let Some(places) = added.places.get(name).filter(|p| p.len() > old.len()) else {
            continue;
        };
        let path = path(name);
        if !now.places.contains_key(name)
            || resolve(base, &path) != Target::Exists
            || resolve(adding, &path) != Target::Exists
            || !matches!(resolve(merged, &path), Target::Missing(_))
        {
            continue;
        }
        let mut unread = before.unread.iter().chain(&left.unread);
        let pointer = format!("#/{}/{name}", at.join("/"));
        if left.places.contains_key(name)
            || unread.any(|text| text.contains(name.as_str()))
            || mentions(file.texts[remover.version()], &pointer)
        {
            continue; // that side was broken already, or may have been
        }
        let place = places.iter().find(|p| !old.contains(p));
        let place = place.or(places.first())?;
        let scheme = printable(name);
        let change = match renamed_to(base, removing, &path) {
            Some(new) => format!(
                "renamed the security scheme `{scheme}` to `{}`",
                printable(new)
            ),
            None => format!("removed the security scheme `{scheme}`"),
        };
        found.push(Finding {
            path: Some(file.path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: scheme,
            side: Some(remover),
            message: format!(
                "{} {change}, but {} added a `security` requirement for it at `{}`",
                remover.name(),
                remover.other().name(),
                printable(place),
            ),
        });
    }
    Some(found)
}

/// Where a document has its security schemes; `None` if its version is not
/// clear.
fn scheme_path(root: &Node) -> Option<&'static [&'static str]> {
    match (root.get("openapi"), root.get("swagger")) {
        (Some(Node::Text(v)), None) if v.starts_with('3') => {
            Some(&["components", "securitySchemes"])
        }
        (None, Some(Node::Text(v))) if v.starts_with('2') => Some(&["securityDefinitions"]),
        _ => None,
    }
}

/// The security requirements of a document.
#[derive(Default)]
struct Uses {
    /// The places that require each scheme.
    places: BTreeMap<String, Vec<String>>,
    /// The source of each value that may hold requirements but is not read.
    unread: Vec<String>,
}

impl Uses {
    /// Only the places the specification has: a schema or an example may have
    /// a `security` key of its own.
    fn of(root: &Node) -> Self {
        let mut uses = Self::default();
        uses.security(root.get("security"), "security");
        uses.path_items(root.get("paths"), "paths");
        if root.get("openapi").is_some() {
            uses.path_items(root.get("webhooks"), "webhooks");
            if let Some(components) = uses.entries(root.get("components")) {
                uses.path_items(components.get("pathItems"), "components.pathItems");
                uses.callbacks(components.get("callbacks"), "components.callbacks");
            }
        }
        uses
    }

    /// The map that `node` is. One that is not read goes to `unread`.
    fn entries<'n>(&mut self, node: Option<&'n Node>) -> Option<&'n BTreeMap<String, Node>> {
        if let Some(Node::Opaque(text)) = node {
            self.unread.push(text.clone());
        }
        node?.map()
    }

    /// A map of path items, the value at the place `at`.
    fn path_items(&mut self, node: Option<&Node>, at: &str) {
        for (path, item) in self.entries(node).into_iter().flatten() {
            if path.starts_with("x-") {
                continue;
            }
            let Some(item) = self.entries(Some(item)) else {
                continue;
            };
            for method in METHODS {
                if let Some(operation) = self.entries(item.get(method)) {
                    let at = format!("{at}.{path}.{method}");
                    self.security(operation.get("security"), &format!("{at}.security"));
                    self.callbacks(operation.get("callbacks"), &format!("{at}.callbacks"));
                }
            }
        }
    }

    fn callbacks(&mut self, node: Option<&Node>, at: &str) {
        for (name, callback) in self.entries(node).into_iter().flatten() {
            self.path_items(Some(callback), &format!("{at}.{name}"));
        }
    }

    /// The value of `security` at the place `at`.
    fn security(&mut self, node: Option<&Node>, at: &str) {
        match node {
            Some(Node::List(items)) => {
                for (i, item) in items.iter().enumerate() {
                    self.requirement(item, &format!("{at}[{i}]"));
                }
            }
            Some(Node::Opaque(text)) => match flow_requirements(text) {
                Some(names) if text.starts_with('[') => {
                    for (i, name) in names.into_iter().enumerate() {
                        self.add(name, format!("{at}[{i}]"));
                    }
                }
                _ => self.unread.push(text.clone()),
            },
            _ => {}
        }
    }

    /// One item of a `security` list.
    fn requirement(&mut self, item: &Node, at: &str) {
        match item {
            Node::Map(map) => {
                for (name, scopes) in map {
                    let is_list = match scopes {
                        Node::List(_) => true,
                        Node::Opaque(text) => text.starts_with('['),
                        _ => false,
                    };
                    self.add(is_list.then_some(name), at.to_string());
                }
            }
            Node::Opaque(text) => match flow_requirements(text) {
                Some(names) if text.starts_with('{') => {
                    for name in names {
                        self.add(name, at.to_string());
                    }
                }
                _ => self.unread.push(text.clone()),
            },
            _ => {}
        }
    }

    fn add(&mut self, name: Option<impl Into<String>>, place: String) {
        if let Some(name) = name {
            self.places.entry(name.into()).or_default().push(place);
        }
    }
}

/// The scheme of each requirement in `[{key: []}, {b: [x]}]` or `{key: []}`,
/// on one line and with at most one key in each map (`None` for `{}`).
/// Anything else is not read.
fn flow_requirements(text: &str) -> Option<Vec<Option<&str>>> {
    let end = flow_end(text)?;
    let after = text.get(end + 1..)?;
    if text.contains('\n') || !yaml_uncommented(after).is_empty() {
        return None;
    }
    let mut rest = match text.starts_with('[') {
        true => text.get(1..end)?.trim(),
        false => text.get(..=end)?,
    };
    let mut names = Vec::new();
    while !rest.is_empty() {
        if !rest.starts_with('{') {
            return None;
        }
        let end = flow_end(rest)?;
        names.push(match rest.get(1..end)?.trim() {
            "" => None,
            entry => Some(flow_requirement(entry)?),
        });
        let after = rest.get(end + 1..)?.trim_start();
        rest = match after.strip_prefix(',') {
            Some(next) => next.trim_start(),
            None if after.is_empty() => after,
            None => return None,
        };
    }
    Some(names)
}

/// The key of `key: [..]`, if that is all of `entry`.
fn flow_requirement(entry: &str) -> Option<&str> {
    let (key, value) = yaml_split_key(entry);
    let key = key?.trim_end();
    let plain = !is_special(entry) && !key.contains(['\\', '\'', ',']);
    let single = value.starts_with('[') && flow_end(value)? + 1 == value.len();
    (plain && single).then_some(key)
}

/// Whether some map of `base` has a key that `side` lacks.
fn loses_key(base: &Node, side: &Node) -> bool {
    match (base, side) {
        (Node::Map(b), Node::Map(s)) => b
            .iter()
            .any(|(key, b)| s.get(key).map_or(true, |s| loses_key(b, s))),
        (Node::Map(b), _) => !b.is_empty(),
        _ => false,
    }
}

/// The new name of the entry at `path`: the only new key beside it with the
/// same value, if no other lost entry had that value.
fn renamed_to<'n>(base: &Node, side: &'n Node, path: &[String]) -> Option<&'n str> {
    let (name, parent) = path.split_last()?;
    let map_at = |root: &'n Node| root.at(parent)?.map();
    let new = map_at(side)?;
    let old = base.at(parent)?.map()?;
    let value = old.get(name)?;
    let mut lost = old
        .iter()
        .filter(|(k, v)| !new.contains_key(*k) && *v == value);
    let mut added = new
        .iter()
        .filter(|(k, v)| !old.contains_key(*k) && *v == value);
    let (_, (to, _)) = (lost.next()?, added.next()?);
    (lost.next().is_none() && added.next().is_none()).then_some(to)
}

/// Whether `text` has `pointer`, or a pointer to something below it, in any
/// place: a comment is enough.
fn mentions(text: &str, pointer: &str) -> bool {
    let in_name = |c: char| c.is_alphanumeric() || matches!(c, '.' | '_' | '-' | '~' | '%');
    text.match_indices(pointer)
        .any(|(i, _)| !text[i + pointer.len()..].starts_with(in_name))
}

/// `text` without control characters: a decoded key may hold a newline or an
/// escape sequence, which must not reach a terminal or a CI log.
fn printable(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c.is_control() {
            true => out.extend(c.escape_default()),
            false => out.push(c),
        }
    }
    out
}

/// A value of a YAML or JSON document.
#[derive(Debug, PartialEq)]
enum Node {
    Map(BTreeMap<String, Node>),
    List(Vec<Node>),
    /// A scalar on one line.
    Text(String),
    /// Null, or no value.
    Empty,
    /// The source of a YAML value that is not read any further.
    Opaque(String),
}

impl Node {
    fn map(&self) -> Option<&BTreeMap<String, Node>> {
        match self {
            Node::Map(map) => Some(map),
            _ => None,
        }
    }

    fn get(&self, key: &str) -> Option<&Node> {
        self.map()?.get(key)
    }

    fn at(&self, path: &[String]) -> Option<&Node> {
        path.iter().try_fold(self, |node, key| node.get(key))
    }
}

/// Where a pointer leads.
#[derive(Debug, PartialEq)]
enum Target {
    Exists,
    /// Nowhere: only this many of its segments exist.
    Missing(usize),
    Unknown,
}

/// The decoded segments of a local pointer (`#/a/b`); `None` if there is any
/// doubt about how a tool reads it.
fn segments(pointer: &str) -> Option<Vec<String>> {
    let decode = |raw: &str| {
        let bad = |c: char| c == '%' || c.is_control();
        let text = raw.replace("~1", "/").replace("~0", "~");
        // Each escape is one byte shorter decoded.
        let escapes = raw.matches('~').count();
        let valid = !raw.is_empty() && !raw.contains(bad) && raw.len() - text.len() == escapes;
        valid.then_some(text)
    };
    pointer.strip_prefix("#/")?.split('/').map(decode).collect()
}

fn resolve(root: &Node, path: &[String]) -> Target {
    let mut node = root;
    for (i, key) in path.iter().enumerate() {
        node = match node {
            // `$id` makes it a document of its own.
            Node::Map(map) if i > 0 && map.contains_key("$id") => return Target::Unknown,
            Node::Map(map) => match map.get(key) {
                Some(value) => value,
                None if map.contains_key("$ref") => return Target::Unknown,
                None => return Target::Missing(i),
            },
            Node::Empty => return Target::Missing(i),
            Node::List(_) | Node::Text(_) | Node::Opaque(_) => return Target::Unknown,
        };
    }
    Target::Exists
}

/// Each local `$ref` of a document, with the places that have it.
fn refs(root: &Node) -> BTreeMap<String, Vec<String>> {
    let mut found = BTreeMap::new();
    collect_refs(root, "", "", &mut found);
    found
}

/// [`refs`] of `node`, the value of `key` at the place `at`.
fn collect_refs(node: &Node, key: &str, at: &str, found: &mut BTreeMap<String, Vec<String>>) {
    match node {
        Node::Map(map) if !map.contains_key("$id") => {
            if let Some(Node::Text(pointer)) = map.get("$ref") {
                if pointer.starts_with("#/") {
                    let places = found.entry(pointer.clone()).or_default();
                    places.push(at.to_string());
                }
            }
            for (name, value) in map {
                if !holds_data(name, key) {
                    let dot = if at.is_empty() { "" } else { "." };
                    collect_refs(value, name, &format!("{at}{dot}{name}"), found);
                }
            }
        }
        Node::List(items) => {
            for (i, item) in items.iter().enumerate() {
                collect_refs(item, "", &format!("{at}[{i}]"), found);
            }
        }
        _ => {}
    }
}

/// Whether the value of `key`, in the map that is the value of `parent`, may
/// be plain data, in which a `$ref` means nothing.
fn holds_data(key: &str, parent: &str) -> bool {
    match key {
        "example" | "examples" | "enum" | "const" => true,
        // The response for every other status code.
        "default" => parent != "responses",
        _ => key.starts_with("x-"),
    }
}

impl<'de> Deserialize<'de> for Node {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(NodeVisitor)
    }
}

struct NodeVisitor;

impl<'de> Visitor<'de> for NodeVisitor {
    type Value = Node;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a JSON value without repeated keys")
    }

    fn visit_bool<E>(self, v: bool) -> Result<Node, E> {
        Ok(Node::Text(v.to_string()))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Node, E> {
        Ok(Node::Text(v.to_string()))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Node, E> {
        Ok(Node::Text(v.to_string()))
    }

    fn visit_f64<E>(self, v: f64) -> Result<Node, E> {
        Ok(Node::Text(v.to_string()))
    }

    fn visit_str<E>(self, v: &str) -> Result<Node, E> {
        Ok(Node::Text(v.to_string()))
    }

    fn visit_string<E>(self, v: String) -> Result<Node, E> {
        Ok(Node::Text(v))
    }

    fn visit_unit<E>(self) -> Result<Node, E> {
        Ok(Node::Empty)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Node, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element()? {
            items.push(item);
        }
        Ok(Node::List(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<Node, A::Error> {
        let mut map = BTreeMap::new();
        while let Some((key, value)) = access.next_entry()? {
            if map.insert(key, value).is_some() {
                return Err(de::Error::custom("a key is repeated"));
            }
        }
        Ok(Node::Map(map))
    }
}

/// A line that is neither blank nor a comment: its column and its text from
/// there, without trailing space.
type Line<'a> = (usize, &'a str);

/// The lines of a YAML file, or `None` for a template. A `#` line of a block
/// scalar is dropped too; nothing here reads those.
fn lines(text: &str) -> Option<Vec<Line<'_>>> {
    if text.contains("{%") {
        return None;
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let lines = text.lines().map(|l| {
        let own = l.trim_start_matches(' ');
        (l.len() - own.len(), own.trim_end())
    });
    let mut lines = lines
        .filter(|(_, l)| !l.is_empty() && !l.starts_with('#'))
        .peekable();
    lines.next_if_eq(&(0, "---"));
    Some(lines.collect())
}

fn is_item(text: &str) -> bool {
    text == "-" || text.starts_with("- ")
}

/// Whether `text` starts a flow collection, a block scalar, an anchor, an
/// alias or a tag. [`yaml_split_key`] would find a key in some of those.
fn is_special(text: &str) -> bool {
    text.starts_with(['{', '[', '|', '>', '&', '*', '!'])
}

/// The value that `lines` are. This and the functions below return `None`
/// for what is not certainly valid YAML, which makes the whole file silent.
fn node(lines: &[Line], depth: usize) -> Option<Node> {
    if depth > MAX_DEPTH {
        return None;
    }
    let Some((&(_, first), rest)) = lines.split_first() else {
        return Some(Node::Empty);
    };
    if is_item(first) {
        let items = block_items(lines)?;
        let items = items.iter().map(|item| node(item, depth + 1));
        return Some(Node::List(items.collect::<Option<_>>()?));
    }
    if !is_special(first) && yaml_split_key(first).0.is_some() {
        return block_map(lines, depth);
    }
    inline(first, rest)
}

/// The block map that `lines` are.
fn block_map(lines: &[Line], depth: usize) -> Option<Node> {
    let &(level, _) = lines.first()?;
    let mut map = BTreeMap::new();
    let mut rest = lines;
    while let Some((&(column, text), after)) = rest.split_first() {
        if column != level || is_item(text) {
            return None;
        }
        let (key, value) = split_key(text)?;
        // A list may start in the column of its key.
        let below = after
            .iter()
            .take_while(|(c, t)| *c > level || (*c == level && is_item(t)))
            .count();
        let (body, next) = after.split_at(below);
        let value = match yaml_uncommented(value) {
            "" => node(body, depth + 1)?,
            _ => inline(value, body)?,
        };
        if map.insert(key.to_string(), value).is_some() {
            return None;
        }
        rest = next;
    }
    Some(Node::Map(map))
}

/// Split `key: value` of a block map, or `None` if the key is not a plain or
/// quoted scalar without escapes.
fn split_key(text: &str) -> Option<(&str, &str)> {
    let (key, value) = yaml_split_key(text);
    let key = key?;
    if text.starts_with(['"', '\'']) {
        let spaced = value.is_empty() || !text.strip_suffix(value)?.ends_with(':');
        let plain = !key.contains('\\') && !key.contains("''");
        return (spaced && plain).then_some((key, value));
    }
    let odd = is_special(text) || text.starts_with(['%', '@', '`', ',', ']', '}']);
    (!odd && !text.starts_with("? ")).then_some((key.trim_end(), value))
}

/// The items of the block list that `lines` are, each without its dash.
fn block_items<'a>(lines: &[Line<'a>]) -> Option<Vec<Vec<Line<'a>>>> {
    let &(level, _) = lines.first()?;
    let mut items: Vec<Vec<Line>> = Vec::new();
    for &(column, text) in lines {
        if column > level {
            items.last_mut()?.push((column, text));
            continue;
        }
        if column < level || !is_item(text) {
            return None;
        }
        let item = text.strip_prefix('-')?.trim_start();
        items.push(match yaml_uncommented(item) {
            "" => Vec::new(),
            _ => vec![(column + text.len() - item.len(), item)],
        });
    }
    Some(items)
}

/// The value that starts with `first`, which is not empty, and goes on in the
/// lines `below`.
fn inline(first: &str, below: &[Line]) -> Option<Node> {
    let whole = || {
        let below = below.iter().map(|(_, text)| *text);
        let all: Vec<&str> = std::iter::once(first).chain(below).collect();
        all.join("\n")
    };
    if first.starts_with(['{', '[']) {
        return flow(whole());
    }
    if first.starts_with(['|', '>']) {
        return is_yaml_block_header(first).then(|| Node::Opaque(whole()));
    }
    if is_special(first) {
        return Some(Node::Opaque(whole()));
    }
    if let Some((content, after)) = yaml_quoted(first) {
        let closed = first.len() >= content.len() + 2 && yaml_uncommented(after).is_empty();
        if !closed || !below.is_empty() {
            return None;
        }
        return Some(scalar(first).unwrap_or_else(|| Node::Opaque(first.to_string())));
    }
    let is_plain = |text: &str| {
        let text = yaml_uncommented(text);
        !text.contains(": ") && !text.ends_with(':')
    };
    if !below.iter().all(|(_, text)| is_plain(text)) || !is_plain(first) || is_item(first) {
        return None;
    }
    let value = scalar(first)?;
    Some(match below {
        [] => value,
        _ => Node::Opaque(whole()),
    })
}

/// A scalar on one line, quoted or not; `None` for an escape, an alias, a tag
/// or a flow collection.
fn scalar(text: &str) -> Option<Node> {
    let Some((content, after)) = yaml_quoted(text) else {
        let text = yaml_uncommented(text);
        return match text {
            "" | "~" | "null" | "Null" | "NULL" => Some(Node::Empty),
            _ if text.starts_with(|c| "&*!|>{}[]%@`,".contains(c)) => None,
            _ => Some(Node::Text(text.to_string())),
        };
    };
    let closed = text.len() >= content.len() + 2;
    let plain = !content.contains(['\\', '\'']);
    (closed && plain && yaml_uncommented(after).is_empty()).then(|| Node::Text(content.to_string()))
}

/// The flow collection `text`. Only an empty one and a map with one key and
/// a scalar (`{ $ref: "#/a" }`) are read.
fn flow(text: String) -> Option<Node> {
    let end = flow_end(&text)?;
    if !text[end + 1..]
        .lines()
        .all(|l| yaml_uncommented(l).is_empty())
    {
        return None;
    }
    let inner = text[1..end].trim();
    let is_map = text.starts_with('{');
    if inner.is_empty() {
        return Some(match is_map {
            true => Node::Map(BTreeMap::new()),
            false => Node::List(Vec::new()),
        });
    }
    let single = is_map && !inner.contains([',', '\n']) && !is_special(inner);
    let entry = || {
        let (key, value) = yaml_split_key(inner);
        let key = key.filter(|k| !k.contains(['\\', '\'']))?;
        Some((key.trim_end().to_string(), scalar(value)?))
    };
    match single.then(entry).flatten() {
        Some(entry) => Some(Node::Map(BTreeMap::from([entry]))),
        None => Some(Node::Opaque(text)),
    }
}

/// Where the bracket that `text` starts with is closed.
fn flow_end(text: &str) -> Option<usize> {
    let mut open = Vec::new();
    let mut chars = text.char_indices();
    // The last character, and the last one that is not a space.
    let (mut last, mut before) = (' ', ' ');
    while let Some((i, c)) = chars.next() {
        match c {
            '"' | '\'' if "{[,: ".contains(before) => loop {
                match chars.next()?.1 {
                    '\\' if c == '"' => {
                        chars.next()?;
                    }
                    q if q == c => break,
                    _ => {}
                }
            },
            '#' if last.is_whitespace() => {
                chars.find(|&(_, c)| c == '\n')?;
                last = '\n';
                continue;
            }
            '{' => open.push('}'),
            '[' => open.push(']'),
            '}' | ']' => {
                if open.pop() != Some(c) {
                    return None;
                }
                if open.is_empty() {
                    return Some(i);
                }
            }
            _ => {}
        }
        last = c;
        if !c.is_whitespace() {
            before = c;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "openapi: 3.0.0\nk: 1\nz: 1\n";

    /// Nothing is parsed for a file without removers.
    #[test]
    fn the_text_alone_rules_out_other_edits() {
        let with_ref = "openapi: 3.0.0\nk: 1\nz: 1\na:\n  $ref: '#/k'\n";
        let inserted = "openapi: 3.0.0\nk: 1\ny: 1\nz: 1\n";
        let removed = "openapi: 3.0.0\nz: 1\n";
        for (path, ours, theirs, want) in [
            ("a.yaml", removed, with_ref, vec![MergeSide::Ours]),
            ("a.JSON", with_ref, removed, vec![MergeSide::Theirs]),
            ("a.yaml", removed, inserted, vec![]),
            ("a.yaml", inserted, with_ref, vec![]),
            ("a.yaml", BASE, with_ref, vec![]),
            ("a.txt", removed, with_ref, vec![]),
        ] {
            let f = FileVersions {
                path,
                base: BASE,
                ours,
                theirs,
                merged: with_ref,
            };
            assert_eq!(removers(&f), want, "{path}\n{ours}\n{theirs}");
        }
    }

    #[test]
    fn adder_and_merged_are_parsed_only_after_a_loss() {
        let f = FileVersions {
            path: "a.yaml",
            base: BASE,
            ours: "openapi: 3.0.0\nk: 2\nz: 1\n",
            theirs: "openapi: 3.0.0\nk: 1\nz: 1\na:\n  $ref: '#/k'\n",
            merged: "openapi: 3.0.0\nk: 2\nz: 1\na:\n  $ref: '#/k'\n",
        };
        assert_eq!(removers(&f), [MergeSide::Ours]);
        let file = File::new(&f);
        assert_eq!(check_side(&file, MergeSide::Ours), None);
        let parsed = file.roots.each_ref().map(|r| r.get().is_some());
        assert_eq!(parsed, [true, true, false, false]);
    }

    const SCHEMES: &str = "openapi: 3.0.0\npaths: {}\ncomponents:\n  securitySchemes:\n    \
         key:\n      type: http\n      description: a\n  schemas:\n    A:\n      type: object\n";

    #[test]
    fn the_text_alone_rules_out_edits_without_a_lost_scheme() {
        let used = format!("{SCHEMES}security:\n  - key: []\n");
        let renamed = SCHEMES.replace("key:", "token:");
        let endpoint = SCHEMES.replace("paths: {}", "paths:\n  /a:\n    get: {}");
        let described = SCHEMES.replace("description: a", "description: b");
        let schema = SCHEMES.replace("    A:", "    B:");
        for (path, ours, theirs, want) in [
            ("a.yaml", &renamed, &used, vec![MergeSide::Ours]),
            ("a.json", &used, &renamed, vec![MergeSide::Theirs]),
            ("a.txt", &renamed, &used, vec![]),
            ("a.yaml", &endpoint, &used, vec![]),
            ("a.yaml", &described, &used, vec![]),
            ("a.yaml", &schema, &used, vec![]),
            ("a.yaml", &renamed, &endpoint, vec![]),
            ("a.yaml", &renamed, &described, vec![]),
        ] {
            let f = FileVersions {
                path,
                base: SCHEMES,
                ours,
                theirs,
                merged: &used,
            };
            assert_eq!(scheme_removers(&f), want, "{path}\n{ours}\n{theirs}");
        }
    }

    #[test]
    fn adder_and_merged_are_parsed_only_after_a_lost_scheme() {
        let used = format!("{SCHEMES}security:\n  - key: []\n");
        let described = SCHEMES.replace("description: a", "description: b");
        let f = FileVersions {
            path: "a.yaml",
            base: SCHEMES,
            ours: &described,
            theirs: &used,
            merged: &used,
        };
        let file = File::new(&f);
        assert_eq!(check_schemes(&file, MergeSide::Ours), None);
        let parsed = file.roots.each_ref().map(|r| r.get().is_some());
        assert_eq!(parsed, [true, true, false, false]);
    }

    #[test]
    fn keys_of_a_line_are_found_in_every_style() {
        for (line, want) in [
            ("  - key: []", vec!["key"]),
            (
                "security: [{key: []}, {\"b\": [x]}]",
                vec!["security", "key", "b"],
            ),
            ("  \"key\": [", vec!["key"]),
            ("- - key: # c", vec!["key"]),
            ("type: http", vec![]),
            ("- key", vec![]),
            ("", vec![]),
        ] {
            assert_eq!(keys(line).collect::<Vec<_>>(), want, "{line}");
        }
    }

    #[test]
    fn flow_requirements_are_read_or_refused() {
        for (text, want) in [
            ("[{key: []}, {b: [x, y]}]", vec![Some("key"), Some("b")]),
            ("[{}, { \"key\": [] },] # c", vec![None, Some("key")]),
            ("{key: []}", vec![Some("key")]),
        ] {
            assert_eq!(flow_requirements(text), Some(want), "{text}");
        }
        for bad in [
            "",
            "x",
            "[",
            "[{",
            "[{key: [}]",
            "[{key: []}\n]",
            "[key]",
            "[{key: []} {b: []}]",
            "[{key: x}]",
            "[{key: [], b: []}]",
            "[{a, key: []}]",
            "[{'a''b': []}]",
            "[{\"\\n\": []}]",
            "[{&a key: []}]",
            "[{key: []}] x",
        ] {
            assert_eq!(flow_requirements(bad), None, "{bad}");
        }
    }

    #[test]
    fn pointers_decode_or_are_refused() {
        let ok = |p: &str| segments(p).unwrap();
        assert_eq!(ok("#/paths/~1a~1{b}/get"), ["paths", "/a/{b}", "get"]);
        assert_eq!(ok("#/a~0b/~01"), ["a~b", "~1"]);
        for bad in ["#", "#/", "#/a/", "#//a", "#/a~", "#/~2", "#/a%20b", "a#/b"] {
            assert_eq!(segments(bad), None, "{bad}");
        }
    }

    #[test]
    fn yaml_that_is_not_valid_is_refused() {
        for bad in [
            "a: b: c\n",
            "a: b\n  c: d\n",
            "a: [b\nc: d\n",
            "a: [b}\n",
            "a: \"b\n",
            "a: \"b\" c\n",
            "a: 1\na: 2\n",
            "a: - b\n",
            "a: @b\n",
            "\"a\":b\n",
            "a:\n  - b\n  c: d\n",
            "a: 1\n---\nb: 1\n",
            "{{ a }}: 1\n",
        ] {
            assert_eq!(lines(bad).and_then(|l| node(&l, 0)), None, "{bad}");
        }
    }

    #[test]
    fn yaml_and_json_give_the_same_tree() {
        let yaml = "a: # c\n- b: \"1\"\n  c: {}\n-\n  d: ~\n- - e # f\n- { $ref: \"#/a\" } # g\n'h' : []\ni:\n  j\n";
        let json = r##"{"a": [{"b": 1, "c": {}}, {"d": null}, ["e"], {"$ref": "#/a"}], "h": [], "i": "j"}"##;
        let want: Node = serde_json::from_str(json).unwrap();
        assert_eq!(node(&lines(yaml).unwrap(), 0), Some(want));
        for opaque in [
            "[a, 'b]', # ]\n c]",
            "|\n  x: y: z",
            "*a",
            "\"\\n\"",
            "{a: 1, b: 2}",
        ] {
            let text = format!("a: {opaque}\n");
            let root = node(&lines(&text).unwrap(), 0).unwrap();
            assert!(matches!(root.get("a"), Some(Node::Opaque(_))), "{opaque}");
        }
    }
}
