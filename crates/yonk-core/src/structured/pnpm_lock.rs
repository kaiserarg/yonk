//! 3-way merge of `pnpm-lock.yaml` (lockfile v5.4 to v9, including the
//! multi-document files pnpm 10+ writes with an environment lockfile).
//!
//! pnpm writes its lockfile as plain block-style YAML: a mapping per line
//! (`key:` or `key: value`), two spaces of indent per level, flow values
//! (`{integrity: ...}`, `[arm64]`) on one line, and a blank line before each
//! top-level section and each entry of `importers`, `packages` and
//! `snapshots`. Each version is parsed into a tree of those lines; the merge
//! only runs when the tree prints back byte for byte, and anything else (a
//! comment, a block sequence, a multi-line scalar, an odd indent, two blank
//! lines in a row, CRLF) is [`Structured::Unsupported`].
//!
//! The trees merge key by key, as [`super::json`] does, down to:
//! - each entry of `packages` (a resolved package, keyed by name and
//!   version): atomic, so the same entry changed differently on the two
//!   sides is a [`Structured::Conflict`];
//! - each dependency of an importer (`importers.<path>.dependencies.<name>`)
//!   or of a v9 snapshot (`snapshots.<key>.dependencies.<name>`): atomic, so
//!   two sides that added different dependencies to the same project merge,
//!   while two sides that moved the same dependency to different versions
//!   conflict;
//! - each member of any other section (`settings`, `overrides`, ...):
//!   atomic.
//!
//! The merged lockfile is checked as well, as for `yarn.lock`: per package
//! name, the merged `packages` (and `snapshots`) entries must be exactly
//! ours or exactly theirs, and every dependency that resolved to an entry on
//! ours or theirs must still resolve in the result; otherwise it is a
//! [`Structured::Conflict`].

use super::Structured;
use std::collections::{HashMap, HashSet};

/// Deepest nesting parsed; deeper input is left to the line merge.
const MAX_DEPTH: usize = 32;

/// One mapping line and everything indented under it.
#[derive(Debug)]
struct Node<'a> {
    /// The key as written (quotes included); `---` for a document marker.
    key: &'a str,
    /// The document this top-level node is in (0 below the top level).
    doc: u32,
    /// The node's first line, `'\n'` included.
    head: &'a str,
    /// The scalar after `key: `, if any.
    value: Option<&'a str>,
    /// A block sequence item (`- value`); its key is the whole line body.
    item: bool,
    /// The head line and all lines under it (no blank line before it).
    text: &'a str,
    /// A blank line precedes the node.
    blank_before: bool,
    children: Vec<Node<'a>>,
}

impl PartialEq for Node<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.blank_before == other.blank_before && self.text == other.text
    }
}

/// Merge three versions of a `pnpm-lock.yaml`. See the module docs.
pub fn merge(base: &str, ours: &str, theirs: &str) -> Structured {
    let (Some(b), Some(o), Some(t)) = (parse(base), parse(ours), parse(theirs)) else {
        return Structured::Unsupported;
    };
    // A trivial merge cannot introduce a dangling reference. Preserve the
    // chosen input verbatim even if it already has one.
    if ours == theirs || theirs == base {
        return Structured::Clean(ours.to_owned());
    }
    if ours == base {
        return Structured::Clean(theirs.to_owned());
    }
    let merged = match merge_children(&b, &o, &t, None, 0) {
        Ok(m) => m,
        // Cut the key path built on the way up.
        Err(Structured::Conflict(Some(key))) => return Structured::conflict_on(&key),
        Err(e) => return e,
    };
    let mut text = String::with_capacity(ours.len() + theirs.len() / 8);
    for n in &merged {
        render(&mut text, n);
    }
    // Our own output must parse; if not, leave it to the line merge.
    let Some(m) = parse(&text) else {
        return Structured::Unsupported;
    };
    if let Some(key) = split_group(&m, &o, &t).or_else(|| broken_reference(&m, &o, &t)) {
        return Structured::conflict_on(&key);
    }
    Structured::Clean(text)
}

/// Parse a whole file; `None` unless it prints back byte for byte.
fn parse(text: &str) -> Option<Vec<Node<'_>>> {
    if !text.ends_with('\n') || text.contains('\r') {
        return None;
    }
    let mut lines = Vec::with_capacity(text.len() / 32);
    let mut pos = 0;
    for l in text.split_inclusive('\n') {
        lines.push((pos, l));
        pos += l.len();
    }
    let mut p = Parser {
        src: text,
        lines,
        i: 0,
        doc: 0,
    };
    let nodes = p.level(0, 0)?;
    if p.i != p.lines.len() || nodes.is_empty() {
        return None;
    }
    let mut printed = String::with_capacity(text.len());
    for n in &nodes {
        render_node(&mut printed, n);
    }
    (printed == text).then_some(nodes)
}

struct Parser<'a> {
    src: &'a str,
    /// (offset, line with its `'\n'`).
    lines: Vec<(usize, &'a str)>,
    i: usize,
    doc: u32,
}

impl<'a> Parser<'a> {
    /// The nodes at `indent`, from the current line on.
    fn level(&mut self, indent: usize, depth: usize) -> Option<Vec<Node<'a>>> {
        if depth > MAX_DEPTH {
            return None;
        }
        let mut nodes = Vec::new();
        loop {
            let save = self.i;
            let mut blank = false;
            while let Some(&(_, l)) = self.lines.get(self.i) {
                if l != "\n" {
                    break;
                }
                if blank {
                    return None; // two blank lines in a row
                }
                blank = true;
                self.i += 1;
            }
            let Some(&(start, line)) = self.lines.get(self.i) else {
                self.i = save; // trailing blank lines: not ours to keep
                break;
            };
            let ind = line.bytes().take_while(|c| *c == b' ').count();
            if ind < indent {
                self.i = save;
                break;
            }
            if ind > indent {
                return None;
            }
            let body = &line[ind..line.len() - 1];
            if body.trim().is_empty() {
                return None; // a whitespace-only line
            }
            let item = indent > 0 && body.starts_with("- ");
            let (key, value) = if indent == 0 && body == "---" {
                (body, None)
            } else if item {
                // A plain or quoted scalar item, as in
                // `transitivePeerDependencies`; nothing nested.
                let v = &body[2..];
                if v.is_empty()
                    || v.starts_with(['-', '?', ':', '&', '*', '!', '|', '>', '#', ' ', '{', '['])
                    || v.contains(": ")
                    || v.ends_with(':')
                    || v.contains(" #")
                {
                    return None;
                }
                (body, None)
            } else {
                split_key(body)?
            };
            if indent == 0 && key == "---" && body != "---" {
                return None;
            }
            self.i += 1;
            let doc = if indent == 0 { self.doc } else { 0 };
            let children = if key == "---" || item {
                Vec::new()
            } else if matches!(value, Some(v) if v.starts_with(['|', '>'])) {
                // A block scalar (pnpm writes long `deprecated:` messages
                // so): the lines indented deeper, and blank lines between
                // them; blank lines after it separate it from what follows.
                let first = self.i;
                let deeper = |l: &str| l.bytes().take_while(|c| *c == b' ').count() > indent;
                while let Some(&(_, l)) = self.lines.get(self.i) {
                    if l == "\n" {
                        let next = self.lines[self.i..].iter().find(|(_, l)| *l != "\n");
                        if !next.is_some_and(|(_, l)| deeper(l)) {
                            break;
                        }
                    } else if !deeper(l) {
                        break;
                    }
                    self.i += 1;
                }
                if self.i == first {
                    return None;
                }
                Vec::new()
            } else {
                self.level(indent + 2, depth + 1)?
            };
            // A plain value and lines under it: a multi-line scalar.
            if value.is_some() && !children.is_empty() {
                return None;
            }
            let end = self.lines.get(self.i).map_or(self.src.len(), |&(s, _)| s);
            nodes.push(Node {
                key,
                doc,
                head: line,
                value,
                item,
                text: &self.src[start..end],
                blank_before: blank,
                children,
            });
            if indent == 0 && key == "---" {
                self.doc += 1;
            }
        }
        // Keys are unique per mapping (per document at the top level).
        let mut seen = HashSet::with_capacity(nodes.len());
        if !nodes.iter().all(|n| seen.insert((n.doc, n.key))) {
            return None;
        }
        Some(nodes)
    }
}

/// `key: value` or `key:`; the key may be quoted. `None` for anything else
/// (comments, sequences, block scalars, anchors and tags).
fn split_key(body: &str) -> Option<(&str, Option<&str>)> {
    if body.starts_with(['#', '-', '?', '&', '*', '!', '|', '>', '%', '@', '`']) {
        return None;
    }
    let key_end = match body.as_bytes()[0] {
        q @ (b'\'' | b'"') => {
            let bytes = body.as_bytes();
            let mut i = 1;
            loop {
                match bytes.get(i)? {
                    b'\\' => return None, // escapes: too subtle to compare by text
                    c if *c == q => {
                        // `''` is an escaped quote in a single-quoted key.
                        if q == b'\'' && bytes.get(i + 1) == Some(&b'\'') {
                            i += 2;
                            continue;
                        }
                        break i + 1;
                    }
                    _ => i += 1,
                }
            }
        }
        _ => {
            let b = body.as_bytes();
            (0..b.len()).find(|&i| b[i] == b':' && matches!(b.get(i + 1), None | Some(b' ')))?
        }
    };
    let key = &body[..key_end];
    let rest = body[key_end..].strip_prefix(':')?;
    if key.is_empty() || key.contains(" #") {
        return None;
    }
    if rest.is_empty() {
        return Some((key, None));
    }
    let value = rest.strip_prefix(' ')?;
    if matches!(value, "|" | "|-" | "|+" | ">" | ">-" | ">+") {
        return Some((key, Some(value))); // a block scalar: see `Parser::level`
    }
    // Anchors, aliases, tags and comments are not pnpm's.
    if value.is_empty()
        || value.starts_with(['|', '>', '&', '*', '!', '#', ' '])
        || value.contains(" #")
    {
        return None;
    }
    Some((key, Some(value)))
}

fn render_node(out: &mut String, n: &Node<'_>) {
    if n.blank_before {
        out.push('\n');
    }
    out.push_str(n.text);
}

/// A node of the merged tree.
enum Out<'n, 'a> {
    /// Taken whole from one side.
    Same(&'n Node<'a>),
    /// Changed on both sides: the shared head, merged children.
    Merged {
        blank_before: bool,
        head: &'a str,
        children: Vec<Out<'n, 'a>>,
    },
}

fn render(out: &mut String, n: &Out<'_, '_>) {
    match n {
        Out::Same(node) => render_node(out, node),
        Out::Merged {
            blank_before,
            head,
            children,
        } => {
            if *blank_before {
                out.push('\n');
            }
            out.push_str(head);
            for c in children {
                render(out, c);
            }
        }
    }
}

/// Whether a node at `depth` (0: top level) of `section` is merged whole.
fn atomic(section: Option<&str>, depth: usize) -> bool {
    match section {
        None => false,
        // Each dependency of an importer, or of a v9 snapshot.
        Some("importers" | "snapshots") => depth >= 3,
        Some("catalogs") => depth >= 2,
        Some(_) => depth >= 1,
    }
}

type Res<T> = Result<T, Structured>;

fn merge_node<'n, 'a>(
    b: Option<&'n Node<'a>>,
    o: Option<&'n Node<'a>>,
    t: Option<&'n Node<'a>>,
    section: Option<&'a str>,
    depth: usize,
) -> Res<Option<Out<'n, 'a>>> {
    if o == t || t == b {
        return Ok(o.map(Out::Same));
    }
    if o == b {
        return Ok(t.map(Out::Same));
    }
    // Changed on both sides, differently.
    let (Some(o), Some(t)) = (o, t) else {
        // Changed on one side, removed on the other.
        let key = o.or(t).map_or("?", |n| unquote(n.key));
        return Err(Structured::Conflict(Some(key.to_owned())));
    };
    let clash = || Structured::Conflict(Some(unquote(o.key).to_owned()));
    if atomic(section, depth)
        || o.head != t.head
        || o.blank_before != t.blank_before
        || o.value.is_some()
        || o.key == "---"
        || [b, Some(o), Some(t)]
            .iter()
            .flatten()
            .any(|n| n.children.iter().any(|c| c.item))
    {
        // Sequences are atomic: a union of items is not a resolution
        // either side made.
        return Err(clash());
    }
    let section = section.or(Some(o.key));
    let bc: &'n [Node<'a>] = match b {
        Some(b) if b.head == o.head => &b.children,
        Some(_) => return Err(clash()),
        None => &[],
    };
    let children =
        merge_children(bc, &o.children, &t.children, section, depth + 1).map_err(|e| match e {
            // The child's key under this node's.
            Structured::Conflict(Some(child)) => {
                Structured::Conflict(Some(format!("{}.{child}", unquote(o.key))))
            }
            e => e,
        })?;
    // A bare mapping head with no children would serialize as YAML null.
    // Leave the choice of omitting the key or writing {} to the caller.
    if children.is_empty() {
        return Err(clash());
    }
    Ok(Some(Out::Merged {
        blank_before: o.blank_before,
        head: o.head,
        children,
    }))
}

/// Key-wise merge of the nodes of one mapping. Order follows ours; a node
/// only theirs has goes right after the node before it in theirs, or in
/// sorted order when every version is sorted (below the top level).
fn merge_children<'n, 'a>(
    b: &'n [Node<'a>],
    o: &'n [Node<'a>],
    t: &'n [Node<'a>],
    section: Option<&'a str>,
    depth: usize,
) -> Res<Vec<Out<'n, 'a>>> {
    let index = |m: &'n [Node<'a>]| -> HashMap<(u32, &'a str), &'n Node<'a>> {
        m.iter().map(|n| ((n.doc, n.key), n)).collect()
    };
    let (bi, oi, ti) = (index(b), index(o), index(t));
    // Below the top level the section is fixed; at the top level each node
    // is its own section.
    let sec = |n: &Node<'a>| section.or(Some(n.key)).filter(|_| depth > 0);
    let mut out: Vec<((u32, &'a str), Out<'n, 'a>)> = Vec::with_capacity(o.len().max(t.len()));
    for on in o {
        let k = (on.doc, on.key);
        let merged = merge_node(
            bi.get(&k).copied(),
            Some(on),
            ti.get(&k).copied(),
            sec(on),
            depth,
        )?;
        if let Some(m) = merged {
            out.push((k, m));
        }
    }
    let sorted = |m: &[Node<'_>]| m.windows(2).all(|w| unquote(w[0].key) < unquote(w[1].key));
    let keep_sorted = depth > 0 && sorted(o) && sorted(t) && sorted(b);
    let mut prev: Option<(u32, &str)> = None;
    for tn in t {
        let k = (tn.doc, tn.key);
        if oi.contains_key(&k) {
            prev = Some(k);
            continue;
        }
        let Some(m) = merge_node(bi.get(&k).copied(), None, Some(tn), sec(tn), depth)? else {
            continue;
        };
        if keep_sorted {
            let at = out.partition_point(|(ok, _)| unquote(ok.1) < unquote(k.1));
            out.insert(at, (k, m));
        } else {
            let mut at = match prev.and_then(|p| out.iter().position(|(ok, _)| *ok == p)) {
                Some(i) => i + 1,
                None => 0,
            };
            while at < out.len() && !ti.contains_key(&out[at].0) && !bi.contains_key(&out[at].0) {
                at += 1;
            }
            out.insert(at, (k, m));
        }
        prev = Some(k);
    }
    Ok(out.into_iter().map(|(_, m)| m).collect())
}

fn unquote(s: &str) -> &str {
    for q in ['\'', '"'] {
        if let Some(inner) = s.strip_prefix(q).and_then(|s| s.strip_suffix(q)) {
            return inner;
        }
    }
    s
}

/// The resolved-package sections of every document: `packages` and
/// `snapshots` entries, as `(doc, section, unquoted key)`.
fn entries<'n, 'a>(doc: &'n [Node<'a>]) -> impl Iterator<Item = (u32, &'a str, &'n Node<'a>)> + 'n {
    doc.iter()
        .filter(|s| matches!(s.key, "packages" | "snapshots"))
        .flat_map(|s| s.children.iter().map(move |e| (s.doc, s.key, e)))
}

/// The package name of an entry key: `/@s/a@1.0.0(b@2)` and `@s/a@1.0.0`
/// give `@s/a`, v5's `/a/1.0.0` gives `/a`.
fn package_name(key: &str) -> &str {
    let k = unquote(key);
    let bare = k.strip_prefix('/').unwrap_or(k);
    if k.starts_with('/') {
        // v5: `/name/version`, `/@scope/name/version`.
        let segs = if bare.starts_with('@') { 2 } else { 1 };
        if let Some((i, _)) = bare.match_indices('/').nth(segs - 1) {
            if bare[i + 1..].starts_with(|c: char| c.is_ascii_digit()) {
                return &k[..i + 1];
            }
        }
    }
    match bare.get(1..).and_then(|r| r.find('@')) {
        Some(i) => &bare[..i + 1],
        None => k,
    }
}

/// Per section and package name, the merged entries must be exactly ours
/// or exactly theirs: two sides that each re-resolved the same package
/// conflict instead of keeping both resolutions.
/// The first package (`<section>.<name>`, by name) whose merged versions
/// are neither ours nor theirs.
fn split_group(m: &[Node<'_>], o: &[Node<'_>], t: &[Node<'_>]) -> Option<String> {
    let (gm, go, gt) = (groups(m), groups(o), groups(t));
    gm.iter()
        .filter(|(k, keys)| go.get(*k) != Some(*keys) && gt.get(*k) != Some(*keys))
        .map(|((_, sec, name), _)| (*sec, *name))
        .min()
        .map(|(sec, name)| format!("{sec}.{name}"))
}

type Groups<'a> = HashMap<(u32, &'a str, &'a str), HashSet<&'a str>>;

fn groups<'a>(d: &[Node<'a>]) -> Groups<'a> {
    let mut g: Groups<'a> = HashMap::new();
    for (doc, sec, e) in entries(d) {
        g.entry((doc, sec, package_name(e.key)))
            .or_default()
            .insert(e.key);
    }
    g
}

/// Every dependency that resolves to a `packages` or `snapshots` entry on
/// ours or theirs must resolve in the merged file too: the first that does
/// not, as `<name>@<version>`.
fn broken_reference(m: &[Node<'_>], o: &[Node<'_>], t: &[Node<'_>]) -> Option<String> {
    let keys = |d: &[Node<'_>]| -> HashSet<String> {
        entries(d)
            .map(|(_, _, e)| unquote(e.key).to_owned())
            .collect()
    };
    let (km, ko, kt) = (keys(m), keys(o), keys(t));
    let mut refs = Vec::new();
    collect_refs(m, &mut refs);
    refs.iter()
        .find(|(name, ver)| {
            !resolves(&km, name, ver) && (resolves(&ko, name, ver) || resolves(&kt, name, ver))
        })
        .map(|(name, ver)| format!("{name}@{ver}"))
}

const DEP_KINDS: [&str; 3] = ["dependencies", "devDependencies", "optionalDependencies"];

/// `(name, version)` of every dependency: importers' (`version:` under the
/// name, or v5's `name: version`), the top-level maps of v5 single-project
/// lockfiles, and those under each resolved package.
fn collect_refs<'a>(doc: &[Node<'a>], out: &mut Vec<(&'a str, &'a str)>) {
    let deps = |kinds: &[Node<'a>], out: &mut Vec<(&'a str, &'a str)>| {
        for kind in kinds.iter().filter(|k| DEP_KINDS.contains(&k.key)) {
            for dep in &kind.children {
                let ver = dep.value.or_else(|| {
                    dep.children
                        .iter()
                        .find(|c| c.key == "version")
                        .and_then(|c| c.value)
                });
                if let Some(v) = ver {
                    out.push((unquote(dep.key), unquote(v)));
                }
            }
        }
    };
    for sec in doc {
        match sec.key {
            "importers" => {
                for imp in &sec.children {
                    deps(&imp.children, out);
                }
            }
            "packages" | "snapshots" => {
                for e in &sec.children {
                    deps(&e.children, out);
                }
            }
            _ => {}
        }
    }
    deps(doc, out);
}

/// Whether `name` at `ver` names an entry, in any lockfile version's key
/// style (`name@ver`, v6's `/name@ver`, v5's `/name/ver`), with or without
/// the peer suffix, or as an npm alias (`ver` = `other@1.0.0`).
fn resolves(keys: &HashSet<String>, name: &str, ver: &str) -> bool {
    let plain = ver.split('(').next().unwrap_or(ver);
    [ver, plain].iter().any(|v| {
        [
            format!("{name}@{v}"),
            format!("/{name}@{v}"),
            format!("/{name}/{v}"),
            (*v).to_owned(),
            format!("/{v}"),
        ]
        .iter()
        .any(|k| keys.contains(k))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "\
lockfileVersion: '9.0'

settings:
  autoInstallPeers: true
  excludeLinksFromLockfile: false

importers:

  .:
    dependencies:
      a:
        specifier: ^1.0.0
        version: 1.0.0
    devDependencies:
      c:
        specifier: ^3.0.0
        version: 3.0.0

packages:

  a@1.0.0:
    resolution: {integrity: sha512-A}

  c@3.0.0:
    resolution: {integrity: sha512-C}

snapshots:

  a@1.0.0: {}

  c@3.0.0:
    dependencies:
      a: 1.0.0
";

    fn clean(base: &str, ours: &str, theirs: &str) -> String {
        match merge(base, ours, theirs) {
            Structured::Clean(s) => s,
            other => panic!("expected clean, got {other:?}"),
        }
    }

    /// `BASE` with a dependency `name@ver` added to the root importer, and
    /// its `packages` and `snapshots` entries.
    fn with_dep(text: &str, name: &str, ver: &str) -> String {
        let mut s = text.replacen(
            "    devDependencies:\n",
            &format!(
                "      {name}:\n        specifier: ^{ver}\n        version: {ver}\n    devDependencies:\n"
            ),
            1,
        );
        // Entries go in sorted order: names between `a` and `c`, added in
        // ascending order.
        let pk = format!("  {name}@{ver}:\n    resolution: {{integrity: sha512-{name}}}\n\n");
        let at = s.find("  c@3.0.0:\n    resolution").unwrap();
        s.insert_str(at, &pk);
        let sn = format!("  {name}@{ver}: {{}}\n\n");
        let at = s.find("  c@3.0.0:\n    dependencies").unwrap();
        s.insert_str(at, &sn);
        s
    }

    #[test]
    fn round_trips_pnpm_layouts() {
        assert!(parse(BASE).is_some());
        let multi = format!("---\n{BASE}\n---\nlockfileVersion: '9.0'\n\nimporters:\n\n  .:\n    configDependencies: {{}}\n");
        assert!(parse(&multi).is_some(), "{multi}");
        let v6 = "lockfileVersion: '6.0'\n\ndependencies:\n  a:\n    specifier: ^1.0.0\n    version: 1.0.0\n\npackages:\n\n  /a@1.0.0:\n    resolution: {integrity: sha512-A}\n    dev: false\n";
        assert!(parse(v6).is_some());
        let block = "packages:\n\n  a@1.0.0:\n    deprecated: |-\n      Old.\n        See: https://x#y\n    resolution: {integrity: sha512-A}\n";
        assert!(parse(block).is_some());
        let blank_inside = "a:\n  m: |-\n    x\n\n    y\n\nb: 1\n";
        let a = &parse(blank_inside).unwrap()[0];
        assert_eq!(a.children[0].text, "  m: |-\n    x\n\n    y\n");
    }

    #[test]
    fn unsupported_inputs() {
        for bad in [
            "a: 1\n# comment\n",
            "a:\n  - x: 1\n",
            "a:\n  - x\n  - x\n",
            "a: |\n",
            "a: |2\n  text\n",
            "a:\n   b: 1\n",
            "a: 1\n\n\nb: 2\n",
            "a: 1\n  \nb: 2\n",
            "a: 1\nb: 2",
            "a: 1\r\nb: 2\r\n",
            "a: 1\na: 2\n",
            "a: &x 1\n",
            "a: 1\n\n",
            "'a\\'b': 1\n",
            "a: 1 # c\n",
            "a: x\n  b: 1\n",
        ] {
            assert!(parse(bad).is_none(), "{bad:?}");
            assert_eq!(merge(BASE, bad, BASE), Structured::Unsupported, "{bad:?}");
        }
    }

    #[test]
    fn parallel_new_dependencies_merge() {
        let ours = with_dep(BASE, "ab", "2.0.0");
        let theirs = with_dep(BASE, "b", "4.0.0");
        let both = with_dep(&with_dep(BASE, "ab", "2.0.0"), "b", "4.0.0");
        assert_eq!(clean(BASE, &ours, &theirs), both);
        assert_eq!(clean(BASE, &theirs, &ours), both);
    }

    #[test]
    fn same_package_bumped_to_different_versions_conflicts() {
        let bump = |v: &str| {
            BASE.replace("version: 1.0.0", &format!("version: {v}"))
                .replace("a@1.0.0", &format!("a@{v}"))
                .replace("      a: 1.0.0", &format!("      a: {v}"))
        };
        let (ours, theirs) = (bump("1.1.0"), bump("1.2.0"));
        assert_eq!(
            merge(BASE, &ours, &theirs).clash_key(),
            Some("importers...dependencies.a")
        );
        // The same bump on both sides is fine.
        assert_eq!(clean(BASE, &ours, &ours), ours);
        // One side only: taken.
        assert_eq!(clean(BASE, &ours, BASE), ours);
    }

    #[test]
    fn same_entry_changed_differently_conflicts() {
        let ours = BASE.replace("sha512-C", "sha512-C2");
        let theirs = BASE.replace("sha512-C", "sha512-C3");
        assert_eq!(
            merge(BASE, &ours, &theirs).clash_key(),
            Some("packages.c@3.0.0")
        );
        // A setting changed both ways.
        let ours = BASE.replace("autoInstallPeers: true", "autoInstallPeers: false");
        let theirs = BASE.replace("autoInstallPeers: true", "autoInstallPeers: 1");
        assert_eq!(
            merge(BASE, &ours, &theirs).clash_key(),
            Some("settings.autoInstallPeers")
        );
        // Changed on one side, removed on the other.
        let ours = BASE.replace("sha512-A", "sha512-A2");
        let theirs = BASE.replace("  a@1.0.0:\n    resolution: {integrity: sha512-A}\n\n", "");
        assert_eq!(
            merge(BASE, &ours, &theirs).clash_key(),
            Some("packages.a@1.0.0")
        );
    }

    #[test]
    fn one_sided_removal_preserves_existing_dangling_reference() {
        let edited = BASE
            .replace("  a@1.0.0:\n    resolution: {integrity: sha512-A}\n\n", "")
            .replace("  a@1.0.0: {}\n\n", "");
        assert_eq!(clean(BASE, &edited, BASE), edited);
        assert_eq!(clean(BASE, BASE, &edited), edited);
        assert_eq!(clean(BASE, &edited, &edited), edited);
    }

    #[test]
    fn complementary_removals_do_not_turn_dependencies_into_null() {
        let head = "lockfileVersion: '9.0'\n\nimporters:\n\n  .:\n    dependencies:\n";
        let a = "      a:\n        version: 1.0.0\n";
        let b = "      b:\n        version: 1.0.0\n";
        assert!(matches!(
            merge(
                &format!("{head}{a}{b}"),
                &format!("{head}{a}"),
                &format!("{head}{b}")
            ),
            Structured::Conflict(_)
        ));
    }

    #[test]
    fn dangling_reference_conflicts() {
        // Ours stops using `a` and drops its entries; theirs adds `b`, which
        // depends on `a@1.0.0`. Entry by entry this merges, but `b` would
        // point at an entry that is gone.
        let ours = "\
lockfileVersion: '9.0'

importers:

  .:
    dependencies:
      c:
        specifier: ^3.0.0
        version: 3.0.0

packages:

  c@3.0.0:
    resolution: {integrity: sha512-C}

snapshots:

  c@3.0.0: {}
";
        let base = "\
lockfileVersion: '9.0'

importers:

  .:
    dependencies:
      a:
        specifier: ^1.0.0
        version: 1.0.0
      c:
        specifier: ^3.0.0
        version: 3.0.0

packages:

  a@1.0.0:
    resolution: {integrity: sha512-A}

  c@3.0.0:
    resolution: {integrity: sha512-C}

snapshots:

  a@1.0.0: {}

  c@3.0.0:
    dependencies:
      a: 1.0.0
";
        let theirs = "\
lockfileVersion: '9.0'

importers:

  .:
    dependencies:
      a:
        specifier: ^1.0.0
        version: 1.0.0
      b:
        specifier: ^2.0.0
        version: 2.0.0
      c:
        specifier: ^3.0.0
        version: 3.0.0

packages:

  a@1.0.0:
    resolution: {integrity: sha512-A}

  b@2.0.0:
    resolution: {integrity: sha512-B}

  c@3.0.0:
    resolution: {integrity: sha512-C}

snapshots:

  a@1.0.0: {}

  b@2.0.0:
    dependencies:
      a: 1.0.0

  c@3.0.0:
    dependencies:
      a: 1.0.0
";
        for d in [base, ours, theirs] {
            assert!(parse(d).is_some(), "{d}");
        }
        assert_eq!(merge(base, ours, theirs).clash_key(), Some("a@1.0.0"));
        assert_eq!(merge(base, theirs, ours).clash_key(), Some("a@1.0.0"));
    }

    #[test]
    fn multi_document_files_merge_per_document() {
        let env = "---\nlockfileVersion: '9.0'\n\nimporters:\n\n  .:\n    configDependencies: {}\n";
        let wrap = |main: &str| format!("---\n{main}\n{env}");
        let ours = with_dep(BASE, "ab", "2.0.0");
        let theirs = with_dep(BASE, "b", "4.0.0");
        let both = with_dep(&with_dep(BASE, "ab", "2.0.0"), "b", "4.0.0");
        assert_eq!(
            clean(&wrap(BASE), &wrap(&ours), &wrap(&theirs)),
            wrap(&both)
        );
    }

    #[test]
    fn package_names() {
        for (key, name) in [
            ("a@1.0.0", "a"),
            ("'@s/a@1.0.0(b@2.0.0)'", "@s/a"),
            ("/@s/a@1.0.0", "@s/a"),
            ("/a@1.0.0", "a"),
            ("/a/1.0.0", "/a"),
            ("/@s/a/1.0.0_b@2", "/@s/a"),
        ] {
            assert_eq!(package_name(key), name, "{key}");
        }
    }
}
