//! 3-way merge of `bun.lock`, the text lockfile of Bun 1.2+
//! (`lockfileVersion` 0 to 2).
//!
//! Bun writes JSON with trailing commas: one member per line, two spaces of
//! indent per level, and one line per entry of `packages` with a blank line
//! between entries. Each version is parsed into a tree of those lines, and
//! anything that would not print back byte for byte (a comment, another
//! layout, a duplicate key, CRLF) is [`Structured::Unsupported`].
//!
//! The trees merge key by key: `workspaces.<path>` and its dependency lists
//! by package name, `packages`, `overrides`, `catalog` and the other maps by
//! key. A `packages` entry and an array are atomic. The same key with
//! different values is a [`Structured::Conflict`], except the project's own
//! version (`workspaces[""].version`), where the higher semver is taken as in
//! `package-lock.json` ([`super::bump::pick_higher`]). So are two different
//! `lockfileVersion`s and a resolved package or workspace version that does
//! not parse.
//!
//! The result is checked as a lockfile too, and conflicts where:
//! - a dependency no longer resolves (a removed package is still named), or
//!   resolves to another version than on the side that wrote it. Bun looks a
//!   name up under the package that needs it, then under each parent;
//! - a package is left that nothing depends on;
//! - a `catalog:` spec or a `patchedDependencies` key lost what it names;
//! - one side changed an override or a catalog entry, and the other has a
//!   dependency on that name which the first never resolved under it.

use super::bump::{self, Scheme, Side};
use super::Structured;
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

/// Deepest nesting parsed; deeper input is left to the line merge.
const MAX_DEPTH: usize = 16;

/// Dependency maps, of a workspace and of a package's metadata.
const DEP_KINDS: [&str; 4] = [
    "dependencies",
    "devDependencies",
    "optionalDependencies",
    "peerDependencies",
];

/// The order Bun writes the top-level members and those of a workspace in.
const ROOT_ORDER: [&str; 9] = [
    "lockfileVersion",
    "configVersion",
    "workspaces",
    "trustedDependencies",
    "patchedDependencies",
    "overrides",
    "catalog",
    "catalogs",
    "packages",
];
const WORKSPACE_ORDER: [&str; 9] = [
    "name",
    "version",
    "bin",
    "binDir",
    "dependencies",
    "devDependencies",
    "optionalDependencies",
    "peerDependencies",
    "optionalPeers",
];

#[derive(Debug, Clone, PartialEq)]
enum Node<'a> {
    /// A value written on the key's line.
    Leaf(&'a str),
    /// An array over several lines: the item lines, whole.
    Array(Vec<&'a str>),
    Object(Vec<(&'a str, Node<'a>)>),
}

type Members<'a> = [(&'a str, Node<'a>)];

fn get<'n, 'a>(m: &'n Members<'a>, key: &str) -> Option<&'n Node<'a>> {
    m.iter().find(|(k, _)| *k == key).map(|(_, v)| v)
}

fn object<'n, 'a>(m: &'n Members<'a>, key: &str) -> &'n Members<'a> {
    match get(m, key) {
        Some(Node::Object(o)) => o,
        _ => &[],
    }
}

/// The contents of a string without escapes.
fn string<'a>(n: &Node<'a>) -> Option<&'a str> {
    match n {
        Node::Leaf(s) => {
            let inner = s.strip_prefix('"')?.strip_suffix('"')?;
            (!inner.contains(['\\', '"'])).then_some(inner)
        }
        _ => None,
    }
}

/// Merge three versions of a `bun.lock`. See the module docs.
pub fn merge(base: &str, ours: &str, theirs: &str) -> Structured {
    let (Some(b), Some(o), Some(t)) = (parse(base), parse(ours), parse(theirs)) else {
        return Structured::Unsupported;
    };
    // A trivial merge cannot break anything the chosen input did not.
    if ours == theirs || theirs == base {
        return Structured::Clean(ours.to_owned());
    }
    if ours == base {
        return Structured::Clean(theirs.to_owned());
    }
    let format = get(&o, "lockfileVersion");
    if format != get(&t, "lockfileVersion") {
        return Structured::conflict_on("lockfileVersion");
    }
    if !matches!(format, Some(Node::Leaf("0" | "1" | "2"))) {
        return Structured::Unsupported;
    }
    let (Some(lb), Some(lo), Some(lt)) = (Lock::read(&b), Lock::read(&o), Lock::read(&t)) else {
        return Structured::Unsupported;
    };
    if let Some(key) = [&lb, &lo, &lt].iter().find_map(|l| l.bad_version.clone()) {
        return Structured::conflict_on(&key);
    }

    let (mut o2, mut t2) = (o.clone(), t.clone());
    let bumped = reconcile_version(&b, &mut o2, &mut t2);
    let mut path = Vec::new();
    let merged = match merge_objects(&b, &o2, &t2, &mut path) {
        Ok(m) => m,
        Err(key) => return Structured::conflict_on(&key),
    };
    let mut text = String::with_capacity(ours.len() + theirs.len() / 8);
    text.push_str("{\n");
    render(&mut text, &merged, 1, false);
    text.push_str("}\n");
    // Our own output must parse; if not, leave it to the line merge.
    let Some(m) = parse(&text) else {
        return Structured::Unsupported;
    };
    let Some(lm) = Lock::read(&m) else {
        return Structured::Unsupported;
    };
    if let Some(key) = lm.broken(&lb, &lo, &lt) {
        return Structured::conflict_on(&key);
    }
    if let Some((ou, tu, side)) = bumped {
        bump::record("workspaces..version", ou, tu, side);
    }
    Structured::Clean(text)
}

/// The project's own version bumped on both sides: set the lower one to the
/// higher, as `package-lock.json` does.
fn reconcile_version<'a>(
    b: &Members<'a>,
    o: &mut [(&'a str, Node<'a>)],
    t: &mut [(&'a str, Node<'a>)],
) -> Option<(&'a str, &'a str, Side)> {
    fn own<'a>(m: &Members<'a>) -> Option<&'a str> {
        string(get(object(object(m, "workspaces"), ""), "version")?)
    }
    let (bv, ov, tv) = (own(b)?, own(o)?, own(t)?);
    let side = bump::pick_higher(bv, ov, tv, Scheme::Semver)?;
    let (from, to) = match side {
        Side::Ours => (&*o, t),
        Side::Theirs => (&*t, o),
    };
    let winner = get(object(object(from, "workspaces"), ""), "version")?.clone();
    let mut members: &mut [(&str, Node)] = to;
    for key in ["workspaces", ""] {
        match members.iter_mut().find(|(k, _)| *k == key) {
            Some((_, Node::Object(inner))) => members = inner,
            _ => return None,
        }
    }
    members.iter_mut().find(|(k, _)| *k == "version")?.1 = winner;
    Some((ov, tv, side))
}

// ---- parsing and printing ----

/// Parse a whole file; `None` unless it prints back byte for byte.
fn parse(text: &str) -> Option<Vec<(&str, Node<'_>)>> {
    let body = text.strip_prefix("{\n")?.strip_suffix("}\n")?;
    if text.contains('\r') {
        return None;
    }
    let mut lines = body.split_inclusive('\n');
    let root = members(&mut lines, 1, false)?;
    let mut printed = String::with_capacity(text.len());
    printed.push_str("{\n");
    render(&mut printed, &root, 1, false);
    printed.push_str("}\n");
    (printed == text && !root.is_empty()).then_some(root)
}

/// The members at `depth`, up to the closing brace (to the end of the file
/// when `close` is false).
fn members<'a>(
    lines: &mut std::str::SplitInclusive<'a, char>,
    depth: usize,
    close: bool,
) -> Option<Vec<(&'a str, Node<'a>)>> {
    if depth > MAX_DEPTH {
        return None;
    }
    let mut out: Vec<(&str, Node)> = Vec::new();
    let mut seen = HashSet::new();
    loop {
        let Some(line) = lines.next() else {
            return (!close).then_some(out);
        };
        if line == "\n" {
            continue; // the printed form decides where blank lines go
        }
        let line = line.strip_suffix('\n')?;
        let indent = line.bytes().take_while(|c| *c == b' ').count();
        if close && indent + 2 == 2 * depth && closes(&line[indent..], '}', depth - 1) {
            return Some(out);
        }
        if indent != 2 * depth {
            return None;
        }
        let rest = line[indent..].strip_prefix('"')?;
        let end = rest.find('"')?;
        let key = &rest[..end];
        if key.contains('\\') || !seen.insert(key) {
            return None;
        }
        let value = rest[end + 1..].strip_prefix(": ")?;
        let node = match value {
            "{" => Node::Object(members(lines, depth + 1, true)?),
            "[" => Node::Array(items(lines, depth)?),
            _ => {
                let value = value.strip_suffix(',')?;
                serde_json::from_str::<serde::de::IgnoredAny>(&json(value)).ok()?;
                Node::Leaf(value)
            }
        };
        out.push((key, node));
    }
}

/// Whether `line` closes a block opened at `depth`: only the root's last
/// member has no comma (the printed form decides which one that is).
fn closes(line: &str, bracket: char, depth: usize) -> bool {
    let rest = line.strip_prefix(bracket);
    rest == Some(",") || (depth == 1 && rest == Some(""))
}

fn items<'a>(lines: &mut std::str::SplitInclusive<'a, char>, depth: usize) -> Option<Vec<&'a str>> {
    let mut out = Vec::new();
    loop {
        let line = lines.next()?;
        let body = line.strip_suffix('\n')?;
        let indent = body.bytes().take_while(|c| *c == b' ').count();
        if indent == 2 * depth && closes(&body[indent..], ']', depth) {
            return Some(out);
        }
        if indent != 2 * depth + 2 {
            return None;
        }
        let value = body[indent..].strip_suffix(',')?;
        serde_json::from_str::<serde::de::IgnoredAny>(&json(value)).ok()?;
        out.push(line);
    }
}

/// A one-line value as JSON: Bun leaves a comma before the `]` of some
/// inline arrays (`"cpu": [ "x64", "ia32", ]`).
fn json(value: &str) -> Cow<'_, str> {
    let bytes = value.as_bytes();
    let (mut quoted, mut escaped) = (false, false);
    let mut drop = Vec::new();
    for (i, c) in bytes.iter().enumerate() {
        if quoted {
            quoted = escaped || *c != b'"';
            escaped = !escaped && *c == b'\\';
        } else if *c == b'"' {
            quoted = true;
        } else if *c == b',' {
            let next = bytes[i + 1..].iter().find(|c| **c != b' ');
            if matches!(next, Some(b']' | b'}')) {
                drop.push(i);
            }
        }
    }
    if drop.is_empty() {
        return Cow::Borrowed(value);
    }
    let mut out = String::with_capacity(value.len());
    let mut at = 0;
    for i in drop {
        out.push_str(&value[at..i]);
        at = i + 1;
    }
    out.push_str(&value[at..]);
    Cow::Owned(out)
}

fn render(out: &mut String, m: &Members<'_>, depth: usize, spaced: bool) {
    for (i, (key, node)) in m.iter().enumerate() {
        if spaced && i > 0 {
            out.push('\n');
        }
        indent(out, depth);
        out.push('"');
        out.push_str(key);
        out.push_str("\": ");
        match node {
            Node::Leaf(v) => out.push_str(v),
            Node::Array(items) => {
                out.push_str("[\n");
                items.iter().for_each(|l| out.push_str(l));
                indent(out, depth);
                out.push(']');
            }
            Node::Object(inner) => {
                out.push_str("{\n");
                // Only `packages` has blank lines between its entries.
                render(out, inner, depth + 1, depth == 1 && *key == "packages");
                indent(out, depth);
                out.push('}');
            }
        }
        // The root's last member has no comma.
        if depth > 1 || i + 1 < m.len() {
            out.push(',');
        }
        out.push('\n');
    }
}

fn indent(out: &mut String, depth: usize) {
    (0..depth).for_each(|_| out.push_str("  "));
}

// ---- merging ----

/// A key-wise merge of one object; `Err` holds the dotted path that clashes.
fn merge_objects<'a>(
    b: &Members<'a>,
    o: &Members<'a>,
    t: &Members<'a>,
    path: &mut Vec<&'a str>,
) -> Result<Vec<(&'a str, Node<'a>)>, String> {
    type Index<'n, 'a> = HashMap<&'a str, &'n Node<'a>>;
    fn index<'n, 'a>(m: &'n Members<'a>) -> Index<'n, 'a> {
        m.iter().map(|(k, v)| (*k, v)).collect()
    }
    let (bi, oi, ti) = (index(b), index(o), index(t));
    let pick = |key: &'a str, path: &mut Vec<&'a str>| -> Result<Option<Node<'a>>, String> {
        let (b, o, t) = (bi.get(key), oi.get(key), ti.get(key));
        if o == t || t == b {
            return Ok(o.map(|n| (*n).clone()));
        }
        if o == b {
            return Ok(t.map(|n| (*n).clone()));
        }
        path.push(key);
        // Changed on both sides: only two objects can still merge.
        let (Some(Node::Object(o)), Some(Node::Object(t))) = (o, t) else {
            return Err(path.join("."));
        };
        let b = match b {
            Some(Node::Object(b)) => b.as_slice(),
            None => &[],
            Some(_) => return Err(path.join(".")),
        };
        let inner = merge_objects(b, o, t, path)?;
        // Bun leaves an emptied map out, which neither side wrote.
        if inner.is_empty() {
            return Err(path.join("."));
        }
        path.pop();
        Ok(Some(Node::Object(inner)))
    };

    let order = order_of(path);
    let sorted = |m: &Members<'a>| {
        m.windows(2)
            .all(|w| order(w[0].0, w[1].0) == Ordering::Less)
    };
    let keep_sorted = sorted(b) && sorted(o) && sorted(t);
    let mut out = Vec::with_capacity(o.len().max(t.len()));
    for (key, _) in o {
        if let Some(n) = pick(key, path)? {
            out.push((*key, n));
        }
    }
    let mut prev = None;
    for (key, _) in t {
        if !oi.contains_key(key) {
            let Some(n) = pick(key, path)? else {
                continue;
            };
            let at = if keep_sorted {
                out.partition_point(|(k, _)| order(k, key) == Ordering::Less)
            } else {
                // After the key before it in theirs.
                prev.and_then(|p| out.iter().position(|(k, _)| *k == p))
                    .map_or(0, |i| i + 1)
            };
            out.insert(at, (*key, n));
        }
        prev = Some(*key);
    }
    Ok(out)
}

/// How Bun orders the keys of the object at `path`.
fn order_of(path: &[&str]) -> fn(&str, &str) -> Ordering {
    fn rank(list: &[&str], k: &str) -> usize {
        list.iter().position(|x| *x == k).unwrap_or(list.len())
    }
    match path {
        [] => |a, b| rank(&ROOT_ORDER, a).cmp(&rank(&ROOT_ORDER, b)),
        ["workspaces", _] => |a, b| rank(&WORKSPACE_ORDER, a).cmp(&rank(&WORKSPACE_ORDER, b)),
        // By depth, then by the parent's path, then by name.
        ["packages"] => |a, b| {
            let (a, b) = (segments(a), segments(b));
            a.len()
                .cmp(&b.len())
                .then_with(|| parent(&a).cmp(&parent(&b)))
                .then_with(|| a.last().cmp(&b.last()))
        },
        _ => |a, b| a.cmp(b),
    }
}

/// The package names in a `packages` key: `a/@s/b` is `a` and `@s/b`.
fn segments(key: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut scope = key.starts_with('@');
    for (i, _) in key.match_indices('/') {
        if std::mem::take(&mut scope) {
            continue;
        }
        out.push(&key[start..i]);
        start = i + 1;
        scope = key[start..].starts_with('@');
    }
    out.push(&key[start..]);
    out
}

fn parent(segs: &[&str]) -> String {
    segs[..segs.len().saturating_sub(1)].join("/")
}

// ---- checking ----

/// One version, read as a lockfile.
struct Lock<'n, 'a> {
    root: &'n Members<'a>,
    /// The `packages` entries, by key.
    packages: HashMap<&'a str, Package<'a>>,
    /// The first entry or workspace whose version does not parse.
    bad_version: Option<String>,
}

struct Package<'a> {
    text: &'a str,
    resolution: String,
    info: Map<String, Value>,
}

/// One dependency as written by a package or a workspace.
struct Reference<'a> {
    /// Who names it: a `packages` key, or a workspace path and section.
    from: (&'a str, Option<&'a str>),
    name: String,
    /// What must be the same for another version to have written this too.
    written: String,
    /// The `packages` key it resolves to.
    target: Option<String>,
}

impl<'n, 'a> Lock<'n, 'a> {
    fn read(root: &'n Members<'a>) -> Option<Lock<'n, 'a>> {
        let mut bad_version = None;
        let entries = object(root, "packages");
        let mut packages = HashMap::with_capacity(entries.len());
        for (key, node) in entries {
            let Node::Leaf(text) = node else {
                return None;
            };
            let Ok(Value::Array(parts)) = serde_json::from_str(&json(text)) else {
                return None;
            };
            let mut parts = parts.into_iter();
            let Some(Value::String(resolution)) = parts.next() else {
                return None;
            };
            let info = parts
                .find_map(|v| match v {
                    Value::Object(m) => Some(m),
                    _ => None,
                })
                .unwrap_or_default();
            if !resolution_parses(&resolution) {
                bad_version.get_or_insert_with(|| format!("packages.{key}"));
            }
            packages.insert(
                *key,
                Package {
                    text,
                    resolution,
                    info,
                },
            );
        }
        for (path, ws) in object(root, "workspaces") {
            let Node::Object(ws) = ws else {
                return None;
            };
            if get(ws, "version").is_some_and(|v| !string(v).is_some_and(is_semver)) {
                bad_version.get_or_insert_with(|| format!("workspaces.{path}.version"));
            }
        }
        Some(Lock {
            root,
            packages,
            bad_version,
        })
    }

    /// The entry `name` resolves to from inside `context`.
    fn resolve(&self, context: &[&str], name: &str) -> Option<String> {
        (0..=context.len()).rev().find_map(|i| {
            let mut key = context[..i].join("/");
            if i > 0 {
                key.push('/');
            }
            key.push_str(name);
            self.packages.contains_key(key.as_str()).then_some(key)
        })
    }

    /// Every dependency of every workspace and package.
    fn references(&self) -> Vec<Reference<'a>> {
        let mut out = Vec::new();
        for (path, ws) in object(self.root, "workspaces") {
            let Node::Object(ws) = ws else { continue };
            let own = get(ws, "name").and_then(string);
            let context: Vec<&str> = own.filter(|_| !path.is_empty()).into_iter().collect();
            for kind in DEP_KINDS {
                for (name, spec) in object(ws, kind) {
                    let spec = string(spec).unwrap_or_default();
                    out.push(Reference {
                        from: (path, Some(kind)),
                        name: (*name).to_owned(),
                        written: spec.to_owned(),
                        target: self.resolve(&context, name),
                    });
                }
            }
        }
        for (key, package) in &self.packages {
            let context = segments(key);
            for kind in DEP_KINDS {
                let Some(Value::Object(deps)) = package.info.get(kind) else {
                    continue;
                };
                for name in deps.keys() {
                    out.push(Reference {
                        from: (key, None),
                        name: name.clone(),
                        written: package.text.to_owned(),
                        target: self.resolve(&context, name),
                    });
                }
            }
        }
        out
    }

    /// The entries nothing depends on, from the workspaces down.
    fn unused(&self, refs: &[Reference<'a>]) -> HashSet<&'a str> {
        let mut by_package: HashMap<&str, Vec<&str>> = HashMap::new();
        let mut todo = Vec::new();
        for r in refs {
            let Some(target) = r.target.as_deref() else {
                continue;
            };
            match r.from {
                (_, Some(_)) => todo.push(target),
                (key, None) => by_package.entry(key).or_default().push(target),
            }
        }
        // A workspace's own entry needs no dependant.
        for (_, ws) in object(self.root, "workspaces") {
            if let Node::Object(ws) = ws {
                todo.extend(get(ws, "name").and_then(string));
            }
        }
        let mut used = HashSet::new();
        while let Some(key) = todo.pop() {
            if used.insert(key) {
                todo.extend(by_package.get(key).into_iter().flatten().copied());
            }
        }
        self.packages
            .keys()
            .filter(|k| !used.contains(*k))
            .copied()
            .collect()
    }

    /// What this merged lockfile has wrong that `o` and `t` did not: the
    /// first such key in order.
    fn broken(&self, b: &Lock<'_, '_>, o: &Lock<'_, '_>, t: &Lock<'_, '_>) -> Option<String> {
        let mut bad: Vec<String> = Vec::new();
        let (rm, ro, rt) = (self.references(), o.references(), t.references());

        type Written<'r> = HashMap<((&'r str, Option<&'r str>), &'r str, &'r str), &'r str>;
        fn written<'r>(lock: &'r Lock<'_, '_>, refs: &'r [Reference<'_>]) -> Written<'r> {
            refs.iter()
                .filter_map(|r| {
                    let found = lock.packages.get(r.target.as_deref()?)?;
                    let id = (r.from, r.name.as_str(), r.written.as_str());
                    Some((id, found.resolution.as_str()))
                })
                .collect()
        }
        let (wo, wt) = (written(o, &ro), written(t, &rt));
        for r in &rm {
            let target = r.target.as_deref().map(|k| &*self.packages[k].resolution);
            let id = (r.from, r.name.as_str(), r.written.as_str());
            let sides = [wo.get(&id), wt.get(&id)];
            if sides.iter().any(Option::is_some)
                && !sides.iter().flatten().any(|s| Some(**s) == target)
            {
                bad.push(format!("packages.{}", r.name));
            }
        }

        let (uo, ut) = (o.unused(&ro), t.unused(&rt));
        bad.extend(
            self.unused(&rm)
                .into_iter()
                .filter(|k| !uo.contains(k) && !ut.contains(k))
                .map(|k| format!("packages.{k}")),
        );

        let (mo, mt) = (o.missing_names(&ro), t.missing_names(&rt));
        bad.extend(
            self.missing_names(&rm)
                .into_iter()
                .filter(|k| !mo.contains(k) && !mt.contains(k)),
        );

        // A side that set, changed or dropped an override or a catalog entry
        // resolved only its own dependencies under it.
        for (side, seen) in [(o, &wo), (t, &wt)] {
            let overrides = changed(b.root, side.root, "overrides");
            let mut catalog = changed(b.root, side.root, "catalog");
            let (before, after) = (object(b.root, "catalogs"), object(side.root, "catalogs"));
            for (name, _) in before.iter().chain(after) {
                catalog.extend(changed(before, after, name));
            }
            for r in &rm {
                let name = r.name.as_str();
                let affected = overrides.contains(name)
                    || (catalog.contains(name) && r.written.starts_with("catalog:"));
                let Some(target) = r.target.as_deref().filter(|_| affected) else {
                    continue;
                };
                let id = (r.from, name, r.written.as_str());
                if seen.get(&id) != Some(&&*self.packages[target].resolution) {
                    let map = if overrides.contains(name) {
                        "overrides"
                    } else {
                        "catalog"
                    };
                    bad.push(format!("{map}.{name}"));
                }
            }
        }
        bad.into_iter().min()
    }

    /// `catalog:` specs and patches that name nothing in this file.
    fn missing_names(&self, refs: &[Reference<'a>]) -> HashSet<String> {
        let mut out = HashSet::new();
        for r in refs {
            let (Some(_), Some(catalog)) = (r.from.1, r.written.strip_prefix("catalog:")) else {
                continue;
            };
            let map = if catalog.is_empty() {
                object(self.root, "catalog")
            } else {
                object(object(self.root, "catalogs"), catalog)
            };
            if get(map, &r.name).is_none() {
                out.insert(format!("catalog.{}", r.name));
            }
        }
        let resolved: HashSet<&str> = self
            .packages
            .values()
            .map(|p| p.resolution.as_str())
            .collect();
        for (key, _) in object(self.root, "patchedDependencies") {
            if !resolved.contains(key) {
                out.insert(format!("patchedDependencies.{key}"));
            }
        }
        out
    }
}

/// The keys of the map `name` that differ between two versions.
fn changed<'a>(b: &Members<'a>, side: &Members<'a>, name: &str) -> HashSet<&'a str> {
    let (b, side) = (object(b, name), object(side, name));
    b.iter()
        .chain(side)
        .map(|(key, _)| *key)
        .filter(|key| get(b, key) != get(side, key))
        .collect()
}

/// Whether the version in `name@resolution` is one Bun writes: a semver, or
/// a path, URL or repository under a known prefix.
fn resolution_parses(resolution: &str) -> bool {
    let Some(at) = resolution.get(1..).and_then(|r| r.find('@')) else {
        return false;
    };
    let version = &resolution[at + 2..];
    const PREFIXES: [&str; 11] = [
        "workspace:",
        "file:",
        "link:",
        "root:",
        "github:",
        "git+",
        "git:",
        "http://",
        "https://",
        "./",
        "../",
    ];
    is_semver(version) || PREFIXES.iter().any(|p| version.starts_with(p))
}

/// `1.2.3`, with an optional pre-release and build.
fn is_semver(v: &str) -> bool {
    let (core, build) = v.split_once('+').unwrap_or((v, "0"));
    let (core, pre) = core.split_once('-').unwrap_or((core, "0"));
    let tail = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-')
    };
    let mut parts = core.split('.');
    let number =
        |p: Option<&str>| p.is_some_and(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()));
    number(parts.next())
        && number(parts.next())
        && number(parts.next())
        && parts.next().is_none()
        && tail(pre)
        && tail(build)
}
