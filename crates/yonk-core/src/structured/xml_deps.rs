//! 3-way merge of the dependency lists in XML build files: Maven `pom.xml`,
//! .NET project files (`*.csproj`, `*.fsproj`, `*.vbproj`) and NuGet central
//! package management (`Directory.Packages.props`).
//!
//! Both kinds of project file grow by appending to a list, so two branches
//! that each add a dependency conflict in a line merge even though the lists
//! are sets. This merge finds the lists ("regions") and merges them as keyed
//! sets; everything else in the file goes through the line merge.
//!
//! - **Maven**: a `<dependencies>` element whose children are all
//!   `<dependency>` elements. An entry's key is
//!   `groupId:artifactId:type:classifier` (`type` defaults to `jar`), so a
//!   `test-jar` of an artifact is a separate entry.
//! - **MSBuild**: an `<ItemGroup>` whose children are all
//!   `<PackageReference>` elements, or all `<PackageVersion>` elements (the
//!   central versions in `Directory.Packages.props`), keyed by `Include`
//!   (case-insensitive, as NuGet ids are) or `Update`, plus the item's
//!   `Condition`. The item type is part of the list's place, and a group
//!   mixing item types is left to the line merge.
//!
//! An entry is the element's lines plus the comment and blank lines directly
//! above it; its value is that text. Entries merge like `go.sum` lines: added
//! on one side, kept; changed on one side, the change is taken; removed on
//! one side and unchanged on the other, removed. The same entry changed
//! differently on both sides (two different versions of one artifact, or the
//! same artifact added with two versions) or changed on one side and removed
//! on the other is a [`Structured::Conflict`]. The result keeps our entries
//! in our order with our text; an entry only they added goes right after the
//! entry it follows in their file (after our own additions there).
//!
//! The rest of the file is merged by lines, with each region replaced by one
//! placeholder line that all three versions share.
//!
//! Anything unexpected is [`Structured::Unsupported`], so the line merge runs
//! on the whole file instead: XML that is not well formed (an unclosed or
//! mismatched tag, an unterminated comment, a DOCTYPE with an internal
//! subset), a region whose tags or entries don't sit on lines of their own,
//! a key listed twice in a region, versions that don't have the same regions
//! in the same places, the shared entries in a different relative order on
//! some side, comment or blank lines after the last entry changed on both
//! sides, an MSBuild list whose item type differs across versions, a file
//! with no region at all, or a conflict in the line merge of
//! the rest of the file.

use super::Structured;
use crate::line;
use std::collections::HashMap;

/// Which list a region is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Maven,
    MsBuild,
}

/// Merge three versions of a `pom.xml`, .NET project file or
/// `Directory.Packages.props`, lining the rest of
/// the file up with `diff_algorithm`. See the module docs.
pub fn merge_with(
    base: &str,
    ours: &str,
    theirs: &str,
    diff_algorithm: line::DiffAlgorithm,
) -> Structured {
    match try_merge(base, ours, theirs, diff_algorithm) {
        Ok(text) => Structured::Clean(text),
        Err(s) => s,
    }
}

/// [`merge_with`] with the default line diff.
pub fn merge(base: &str, ours: &str, theirs: &str) -> Structured {
    merge_with(base, ours, theirs, line::DiffAlgorithm::default())
}

/// The placeholder for region `i`: a line that can't occur in any input
/// (inputs containing [`MARK`] are refused).
const MARK: char = '\u{1}';

fn placeholder(i: usize) -> String {
    format!("{MARK}yonk-xml-deps-{i}{MARK}\n")
}

fn try_merge(
    base: &str,
    ours: &str,
    theirs: &str,
    diff_algorithm: line::DiffAlgorithm,
) -> Result<String, Structured> {
    use Structured::Unsupported;
    let (b, o, t) = (doc(base)?, doc(ours)?, doc(theirs)?);
    if b.regions.is_empty()
        || b.regions.len() != o.regions.len()
        || b.regions.len() != t.regions.len()
    {
        return Err(Unsupported);
    }
    let same_places = b
        .regions
        .iter()
        .zip(&o.regions)
        .zip(&t.regions)
        .all(|((b, o), t)| b.id == o.id && b.id == t.id);
    if !same_places {
        return Err(Unsupported);
    }

    // Every region first: a structural conflict wins over anything else.
    let mut merged = Vec::with_capacity(b.regions.len());
    for ((rb, ro), rt) in b.regions.iter().zip(&o.regions).zip(&t.regions) {
        merged.push(merge_region(rb, ro, rt)?);
    }

    let opts = line::MergeOptions {
        diff_algorithm,
        ..line::MergeOptions::default()
    };
    let lm = line::merge_lines_with_options(
        &b.skeleton,
        &o.skeleton,
        &t.skeleton,
        &line::Labels::default(),
        &opts,
    );
    if !lm.is_clean() {
        return Err(Unsupported);
    }
    let cap = lm.text.len() + merged.iter().map(String::len).sum::<usize>();
    let mut out = String::with_capacity(cap);
    let mut rest = lm.text.as_str();
    for (i, body) in merged.iter().enumerate() {
        let mark = placeholder(i);
        let at = rest.find(&mark).ok_or(Unsupported)?;
        // The placeholder must still be a whole line.
        if at > 0 && !rest[..at].ends_with('\n') {
            return Err(Unsupported);
        }
        out.push_str(&rest[..at]);
        out.push_str(body);
        rest = &rest[at + mark.len()..];
    }
    if rest.contains(MARK) {
        return Err(Unsupported);
    }
    out.push_str(rest);
    Ok(out)
}

/// A file with its regions cut out.
struct Doc<'a> {
    /// The file with each region's body replaced by its placeholder line.
    skeleton: String,
    regions: Vec<Region<'a>>,
}

/// One dependency list: the lines between its start and end tag.
struct Region<'a> {
    /// Where the region sits: its ancestors' names and its start tag.
    id: String,
    entries: Vec<Entry<'a>>,
    /// Comment and blank lines after the last entry.
    tail: &'a str,
}

/// One dependency, with the comment and blank lines above it.
struct Entry<'a> {
    key: String,
    text: &'a str,
}

fn doc(text: &str) -> Result<Doc<'_>, Structured> {
    if text.contains(MARK) {
        return Err(Structured::Unsupported);
    }
    let tree = Tree::parse(text).ok_or(Structured::Unsupported)?;
    let mut found = Vec::new();
    tree.find_regions(text, tree.root, &mut Vec::new(), &mut found)?;
    let mut skeleton = String::with_capacity(text.len());
    let mut regions = Vec::with_capacity(found.len());
    let mut last = 0;
    for (i, (start, end, region)) in found.into_iter().enumerate() {
        skeleton.push_str(&text[last..start]);
        skeleton.push_str(&placeholder(i));
        last = end;
        regions.push(region);
    }
    skeleton.push_str(&text[last..]);
    Ok(Doc { skeleton, regions })
}

/// Merge one region's entries; the merged body.
fn merge_region(b: &Region<'_>, o: &Region<'_>, t: &Region<'_>) -> Result<String, Structured> {
    let (bm, om, tm) = (keyed(b)?, keyed(o)?, keyed(t)?);
    if !same_relative_order(b, &bm, o, &om, &tm) || !same_relative_order(b, &bm, t, &tm, &om) {
        return Err(Structured::Unsupported);
    }

    // Our entries, in our order, with their merged text.
    let mut out: Vec<(&str, &str)> = Vec::with_capacity(o.entries.len() + t.entries.len());
    for e in &o.entries {
        let k = e.key.as_str();
        let merged = three_way(bm.get(k), Some(&e.text), tm.get(k)).map_err(|_| clash(k))?;
        if let Some(text) = merged {
            out.push((k, text));
        }
    }
    // Their additions, after the entry they follow in their file.
    let mut anchor: Option<usize> = None;
    for e in &t.entries {
        let k = e.key.as_str();
        if om.contains_key(k) {
            anchor = out.iter().position(|(ok, _)| *ok == k);
            continue;
        }
        let Some(text) = three_way(bm.get(k), None, Some(&e.text)).map_err(|_| clash(k))? else {
            continue;
        };
        let mut at = anchor.map_or(0, |i| i + 1);
        if anchor.is_none() {
            // At the top: keep it before everything, as they had it.
        } else {
            // Skip past our own additions at the same place: ours first.
            while at < out.len() && !bm.contains_key(out[at].0) && om.contains_key(out[at].0) {
                at += 1;
            }
        }
        out.insert(at, (k, text));
        anchor = Some(at);
    }

    let tail = three_way(Some(&b.tail), Some(&o.tail), Some(&t.tail))
        .map_err(|_| Structured::Unsupported)?
        .unwrap_or_default();
    let mut body = String::with_capacity(out.iter().map(|(_, t)| t.len()).sum::<usize>() + 64);
    for (_, text) in &out {
        body.push_str(text);
    }
    body.push_str(tail);
    // Concurrent insertions after the same comment can each inherit it.
    // Fall back if combining entries creates more copies than either input.
    if body.contains("<!--") {
        let ours = comment_counts(o.entries.iter().map(|e| e.text).chain([o.tail]));
        let theirs = comment_counts(t.entries.iter().map(|e| e.text).chain([t.tail]));
        for (comment, count) in comment_counts([body.as_str()]) {
            if count > ours.get(comment).copied().unwrap_or(0)
                && count > theirs.get(comment).copied().unwrap_or(0)
            {
                return Err(Structured::Unsupported);
            }
        }
    }
    Ok(body)
}

fn comment_counts<'a>(parts: impl IntoIterator<Item = &'a str>) -> HashMap<&'a str, usize> {
    let mut counts = HashMap::new();
    for part in parts {
        for rest in part.split("<!--").skip(1) {
            if let Some((comment, _)) = rest.split_once("-->") {
                *counts.entry(comment).or_default() += 1;
            }
        }
    }
    counts
}

/// A conflict on the dependency `key`, named for people: Maven's
/// `groupId:artifactId` (its `:type:classifier` only when not the default
/// `jar` and none), MSBuild's package id (with `|<Condition>` when there is
/// one).
fn clash(key: &str) -> Structured {
    let name = if let Some(ga) = key.strip_suffix(":jar:") {
        ga
    } else if let Some(rest) = key
        .strip_prefix("include:")
        .or_else(|| key.strip_prefix("update:"))
    {
        rest.strip_suffix('|').unwrap_or(rest)
    } else {
        key
    };
    Structured::conflict_on(name)
}

/// The 3-way merge of one value: `Err(Conflict)` when both sides changed it
/// differently.
fn three_way<'a>(
    b: Option<&&'a str>,
    o: Option<&&'a str>,
    t: Option<&&'a str>,
) -> Result<Option<&'a str>, Structured> {
    let merged = if o == t || t == b {
        o
    } else if o == b {
        t
    } else {
        return Err(Structured::Conflict(None));
    };
    Ok(merged.copied())
}

fn keyed<'r, 'a>(r: &'r Region<'a>) -> Result<HashMap<&'r str, &'a str>, Structured> {
    let mut m = HashMap::with_capacity(r.entries.len());
    for e in &r.entries {
        if m.insert(e.key.as_str(), e.text).is_some() {
            return Err(Structured::Unsupported);
        }
    }
    Ok(m)
}

/// Do the entries that base, `side` and `other` all have come in the same
/// order in base and `side`?
fn same_relative_order(
    base: &Region<'_>,
    bm: &HashMap<&str, &str>,
    side: &Region<'_>,
    sm: &HashMap<&str, &str>,
    other: &HashMap<&str, &str>,
) -> bool {
    fn shared<'r>(
        r: &'r Region<'_>,
        m: &'r HashMap<&str, &str>,
        other: &'r HashMap<&str, &str>,
    ) -> impl Iterator<Item = &'r str> + 'r {
        r.entries
            .iter()
            .map(|e| e.key.as_str())
            .filter(move |k| m.contains_key(k) && other.contains_key(k))
    }
    shared(base, sm, other).eq(shared(side, bm, other))
}

// ---------------------------------------------------------------------------
// A small, strict XML reader: enough to find elements and their spans. Not a
// validating parser; it refuses anything it doesn't fully follow.

/// One element, by byte spans into the text.
struct Element<'a> {
    name: &'a str,
    /// The start tag, `<` to `>` inclusive.
    open: (usize, usize),
    /// The end tag; equal to `open` for an empty-element tag.
    close: (usize, usize),
    /// The start tag's attributes, raw.
    attrs: &'a str,
    children: Vec<Node>,
}

#[derive(Clone, Copy)]
enum Node {
    Element(usize),
    Comment(usize, usize),
    /// Character data, CDATA or a processing instruction.
    Text(usize, usize),
}

struct Tree<'a> {
    elements: Vec<Element<'a>>,
    root: usize,
}

impl<'a> Tree<'a> {
    /// Parse `text`; `None` unless it is one well-formed element with only
    /// comments, processing instructions, a simple DOCTYPE and whitespace
    /// around it.
    fn parse(text: &'a str) -> Option<Tree<'a>> {
        let bytes = text.as_bytes();
        let mut elements: Vec<Element<'a>> = Vec::new();
        let mut stack: Vec<usize> = Vec::new();
        let mut root = None;
        let mut i = text.strip_prefix('\u{feff}').map_or(0, |_| 3);
        let push = |elements: &mut Vec<Element<'a>>, stack: &[usize], node: Node| {
            if let Some(&top) = stack.last() {
                elements[top].children.push(node);
            }
        };
        while i < bytes.len() {
            if bytes[i] != b'<' {
                let end = text[i..].find('<').map_or(bytes.len(), |n| i + n);
                if stack.is_empty() && !text[i..end].trim().is_empty() {
                    return None;
                }
                push(&mut elements, &stack, Node::Text(i, end));
                i = end;
                continue;
            }
            let rest = &text[i..];
            if let Some(comment) = rest.strip_prefix("<!--") {
                let end = i + 4 + comment.find("-->")? + 3;
                push(&mut elements, &stack, Node::Comment(i, end));
                i = end;
            } else if rest.starts_with("<![CDATA[") {
                if stack.is_empty() {
                    return None;
                }
                let end = i + rest.find("]]>")? + 3;
                push(&mut elements, &stack, Node::Text(i, end));
                i = end;
            } else if rest.starts_with("<?") {
                let end = i + rest.find("?>")? + 2;
                push(&mut elements, &stack, Node::Text(i, end));
                i = end;
            } else if rest.starts_with("<!") {
                // A DOCTYPE without an internal subset, before the root.
                let len = rest.find('>')? + 1;
                if !stack.is_empty() || root.is_some() || rest[..len].contains('[') {
                    return None;
                }
                i += len;
            } else if let Some(after) = rest.strip_prefix("</") {
                let len = after.find('>')?;
                let name = after[..len].trim_end();
                let top = stack.pop()?;
                if elements[top].name != name || !valid_name(name) {
                    return None;
                }
                let end = i + 2 + len + 1;
                elements[top].close = (i, end);
                i = end;
            } else {
                let len = tag_len(rest)?;
                let inner = &rest[1..len - 1];
                let (inner, empty) = match inner.strip_suffix('/') {
                    Some(s) => (s, true),
                    None => (inner, false),
                };
                let name_len = inner
                    .find(|c: char| c.is_ascii_whitespace())
                    .unwrap_or(inner.len());
                let (name, attrs) = inner.split_at(name_len);
                if !valid_name(name) || (stack.is_empty() && root.is_some()) {
                    return None;
                }
                let idx = elements.len();
                let open = (i, i + len);
                elements.push(Element {
                    name,
                    open,
                    close: open,
                    attrs,
                    children: Vec::new(),
                });
                push(&mut elements, &stack, Node::Element(idx));
                if stack.is_empty() {
                    root = Some(idx);
                }
                if !empty {
                    stack.push(idx);
                }
                i += len;
            }
        }
        if !stack.is_empty() {
            return None;
        }
        Some(Tree {
            elements,
            root: root?,
        })
    }

    /// Collect the regions under element `e`, in document order, as
    /// `(body start, body end, region)`.
    fn find_regions(
        &self,
        text: &'a str,
        e: usize,
        path: &mut Vec<&'a str>,
        found: &mut Vec<(usize, usize, Region<'a>)>,
    ) -> Result<(), Structured> {
        let el = &self.elements[e];
        if let Some(found_region) = self.region(text, e, path)? {
            found.push(found_region);
            return Ok(());
        }
        path.push(el.name);
        for node in &el.children {
            if let Node::Element(c) = *node {
                self.find_regions(text, c, path, found)?;
            }
        }
        path.pop();
        Ok(())
    }

    /// Element `e` as a region, if it is a dependency list. `Err` when it is
    /// one but not laid out one entry per line, which the merge can't
    /// reproduce.
    #[allow(clippy::type_complexity)]
    fn region(
        &self,
        text: &'a str,
        e: usize,
        path: &[&'a str],
    ) -> Result<Option<(usize, usize, Region<'a>)>, Structured> {
        let el = &self.elements[e];
        let kind = match el.name {
            "dependencies" => Kind::Maven,
            "ItemGroup" => Kind::MsBuild,
            _ => return Ok(None),
        };
        // MSBuild lists hold one item type throughout: `PackageReference`
        // (project files) or `PackageVersion` (central package management in
        // `Directory.Packages.props`). A mixed group is not a list.
        let first_child = el.children.iter().find_map(|n| match *n {
            Node::Element(c) => Some(self.elements[c].name),
            _ => None,
        });
        let child_name = match kind {
            Kind::Maven => "dependency",
            Kind::MsBuild => match first_child {
                Some(n @ ("PackageReference" | "PackageVersion")) => n,
                _ => return Ok(None),
            },
        };
        let mut any = false;
        for node in &el.children {
            match *node {
                Node::Element(c) if self.elements[c].name == child_name => any = true,
                Node::Element(_) => return Ok(None),
                Node::Comment(..) => {}
                Node::Text(s, end) => {
                    if !text[s..end].trim().is_empty() {
                        return Ok(None);
                    }
                }
            }
        }
        if !any || el.open == el.close {
            return Ok(None);
        }
        // From here on it is a dependency list; one we can't split by lines
        // goes to the line merge.
        let unsupported = Err(Structured::Unsupported);
        if !alone_on_line(text, el.open.0, el.open.1)
            || !alone_on_line(text, el.close.0, el.close.1)
        {
            return unsupported;
        }
        let body_start = line_end(text, el.open.1);
        let body_end = line_start(text, el.close.0);
        let mut entries = Vec::new();
        let mut from = body_start;
        for node in &el.children {
            let (s, end) = match *node {
                Node::Element(c) => (self.elements[c].open.0, self.elements[c].close.1),
                Node::Comment(s, end) => (s, end),
                Node::Text(..) => continue,
            };
            if !alone_on_line(text, s, end) {
                return unsupported;
            }
            if let Node::Element(c) = *node {
                let Some(key) = self.key(text, kind, c) else {
                    return unsupported;
                };
                let to = line_end(text, end);
                entries.push(Entry {
                    key,
                    text: &text[from..to],
                });
                from = to;
            }
        }
        // The item type is part of the place: a group whose items changed
        // type is not the same list.
        let mut id = path.join("/");
        id.push('/');
        id.push_str(&text[el.open.0..el.open.1]);
        id.push('/');
        id.push_str(child_name);
        Ok(Some((
            body_start,
            body_end,
            Region {
                id,
                entries,
                tail: &text[from..body_end],
            },
        )))
    }

    /// An entry's key; `None` when it lacks the parts that make one.
    fn key(&self, text: &str, kind: Kind, e: usize) -> Option<String> {
        let el = &self.elements[e];
        match kind {
            Kind::Maven => {
                let mut parts: [Option<&str>; 4] = [None; 4];
                for node in &el.children {
                    let Node::Element(c) = *node else { continue };
                    let slot = match self.elements[c].name {
                        "groupId" => 0,
                        "artifactId" => 1,
                        "type" => 2,
                        "classifier" => 3,
                        _ => continue,
                    };
                    if parts[slot].is_some() {
                        return None;
                    }
                    parts[slot] = Some(self.text_of(text, c)?);
                }
                let [Some(g), Some(a), ty, cl] = parts else {
                    return None;
                };
                Some(format!(
                    "{g}:{a}:{}:{}",
                    ty.unwrap_or("jar"),
                    cl.unwrap_or("")
                ))
            }
            Kind::MsBuild => {
                let attrs = attributes(el.attrs)?;
                let get = |n: &str| attrs.iter().find(|(k, _)| *k == n).map(|(_, v)| *v);
                let id = match (get("Include"), get("Update")) {
                    (Some(i), None) => format!("include:{}", i.trim().to_lowercase()),
                    (None, Some(u)) => format!("update:{}", u.trim().to_lowercase()),
                    _ => return None,
                };
                if get("Remove").is_some() {
                    return None;
                }
                Some(format!("{id}|{}", get("Condition").unwrap_or("")))
            }
        }
    }

    /// The trimmed character data of an element with nothing else in it.
    fn text_of<'t>(&self, text: &'t str, e: usize) -> Option<&'t str> {
        let el = &self.elements[e];
        match el.children.as_slice() {
            [Node::Text(s, end)] if !text[*s..*end].starts_with('<') => Some(text[*s..*end].trim()),
            [] => Some(""),
            _ => None,
        }
    }
}

fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_alphabetic() || c == '_' || c == ':')
        && chars.all(|c| c.is_alphanumeric() || matches!(c, '_' | ':' | '-' | '.'))
}

/// The length of the start tag at the start of `s`, `<` to `>`, skipping
/// quoted attribute values.
fn tag_len(s: &str) -> Option<usize> {
    let mut quote = None;
    for (i, c) in s.char_indices().skip(1) {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), _) if c == q => quote = None,
            (None, '<') => return None,
            (None, '>') => return Some(i + 1),
            _ => {}
        }
    }
    None
}

/// `name="value"` pairs; `None` on anything else.
fn attributes(raw: &str) -> Option<Vec<(&str, &str)>> {
    let mut out = Vec::new();
    let mut rest = raw.trim_start();
    while !rest.is_empty() {
        let eq = rest.find('=')?;
        let name = rest[..eq].trim_end();
        if !valid_name(name) {
            return None;
        }
        let after = rest[eq + 1..].trim_start();
        let q = after.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let end = after[1..].find(q)? + 1;
        out.push((name, &after[1..end]));
        rest = after[end + 1..].trim_start();
    }
    Some(out)
}

/// Is `text[s..end]` the only thing on its lines but whitespace?
fn alone_on_line(text: &str, s: usize, end: usize) -> bool {
    let before = &text[line_start(text, s)..s];
    let after_end = text[end..].find('\n').map_or(text.len(), |n| end + n);
    before.trim().is_empty() && text[end..after_end].trim().is_empty() && after_end < text.len()
}

/// The start of the line holding byte `i`.
fn line_start(text: &str, i: usize) -> usize {
    text[..i].rfind('\n').map_or(0, |n| n + 1)
}

/// The start of the line after the one holding byte `i`.
fn line_end(text: &str, i: usize) -> usize {
    text[i..].find('\n').map_or(text.len(), |n| i + n + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const POM: &str = "\
<?xml version=\"1.0\" encoding=\"UTF-8\"?>
<project>
  <modelVersion>4.0.0</modelVersion>
  <artifactId>app</artifactId>
  <dependencies>
    <dependency>
      <groupId>org.slf4j</groupId>
      <artifactId>slf4j-api</artifactId>
      <version>2.0.9</version>
    </dependency>
    <dependency>
      <groupId>junit</groupId>
      <artifactId>junit</artifactId>
      <version>4.13.2</version>
      <scope>test</scope>
    </dependency>
  </dependencies>
</project>
";

    fn dep(g: &str, a: &str, v: &str) -> String {
        format!(
            "    <dependency>\n      <groupId>{g}</groupId>\n      <artifactId>{a}</artifactId>\n      <version>{v}</version>\n    </dependency>\n"
        )
    }

    /// `POM` with `extra` inserted before `</dependencies>`.
    fn pom_with(extra: &str) -> String {
        POM.replace("  </dependencies>", &format!("{extra}  </dependencies>"))
    }

    #[test]
    fn concurrent_insertions_after_one_comment_do_not_duplicate_it() {
        let file = |addition: &str| {
            pom_with(&format!(
                "    <!-- c2 -->\n{addition}{}",
                dep("g2", "a2", "2.0")
            ))
        };
        let ours = file(&dep("g100", "a100", "100.1"));
        let theirs = file(&dep("g200", "a200", "200.1"));
        assert_eq!(merge(&file(""), &ours, &theirs), Structured::Unsupported);
    }

    #[test]
    fn parallel_additions_merge_in_order_ours_first() {
        let a = dep("com.google.guava", "guava", "33.0.0-jre");
        let b = dep("org.apache.commons", "commons-lang3", "3.14.0");
        let ours = pom_with(&a);
        let theirs = pom_with(&b);
        let want = pom_with(&format!("{a}{b}"));
        assert_eq!(merge(POM, &ours, &theirs), Structured::Clean(want));
    }

    #[test]
    fn same_artifact_two_versions_conflicts() {
        let ours = POM.replace("2.0.9", "2.0.12");
        let theirs = POM.replace("2.0.9", "2.0.11");
        assert_eq!(
            merge(POM, &ours, &theirs).clash_key(),
            Some("org.slf4j:slf4j-api")
        );
        // Added on both sides with different versions.
        let ours = pom_with(&dep("g", "a", "1"));
        let theirs = pom_with(&dep("g", "a", "2"));
        assert_eq!(merge(POM, &ours, &theirs).clash_key(), Some("g:a"));
        // Bumped on one side, removed on the other.
        let removed = POM.replace(&dep("org.slf4j", "slf4j-api", "2.0.9"), "");
        let bumped = POM.replace("2.0.9", "2.0.12");
        assert_eq!(
            merge(POM, &removed, &bumped).clash_key(),
            Some("org.slf4j:slf4j-api")
        );
        assert_eq!(
            merge(POM, &bumped, &removed).clash_key(),
            Some("org.slf4j:slf4j-api")
        );
    }

    #[test]
    fn one_side_bump_and_other_side_add_merge() {
        let ours = POM.replace("2.0.9", "2.0.12");
        let theirs = pom_with(&dep("g", "a", "1"));
        let want = pom_with(&dep("g", "a", "1")).replace("2.0.9", "2.0.12");
        assert_eq!(merge(POM, &ours, &theirs), Structured::Clean(want.clone()));
        assert_eq!(merge(POM, &theirs, &ours), Structured::Clean(want));
    }

    #[test]
    fn classifier_and_type_are_part_of_the_key() {
        let tj = "    <dependency>\n      <groupId>junit</groupId>\n      <artifactId>junit</artifactId>\n      <type>test-jar</type>\n    </dependency>\n";
        let cl = "    <dependency>\n      <groupId>junit</groupId>\n      <artifactId>junit</artifactId>\n      <classifier>sources</classifier>\n    </dependency>\n";
        let want = pom_with(&format!("{tj}{cl}"));
        assert_eq!(
            merge(POM, &pom_with(tj), &pom_with(cl)),
            Structured::Clean(want)
        );
    }

    #[test]
    fn duplicate_key_is_unsupported() {
        let dup = pom_with(&dep("junit", "junit", "4.12"));
        let other = pom_with(&dep("g", "a", "1"));
        assert_eq!(merge(POM, &dup, &other), Structured::Unsupported);
    }

    #[test]
    fn malformed_xml_is_unsupported() {
        let good = pom_with(&dep("g", "a", "1"));
        for bad in [
            POM.replace("</dependencies>", "</dependency>"),
            POM.replace("<project>", "<project"),
            POM.replace("  <modelVersion>", "  <!-- open\n  <modelVersion>"),
            POM.replace("</project>\n", ""),
            format!("{POM}<extra/>\n"),
            POM.replace("<project>", "<!DOCTYPE p [ <!ENTITY x \"y\"> ]>\n<project>"),
            POM.replace("<version>2.0.9", "<version a=\"1>2.0.9"),
        ] {
            assert_eq!(merge(POM, &bad, &good), Structured::Unsupported, "{bad}");
            assert_eq!(merge(&bad, &good, POM), Structured::Unsupported, "{bad}");
        }
    }

    /// Acceptance: malformed XML gets exactly the line merge's result.
    #[test]
    fn malformed_xml_returns_the_line_merge_result() {
        use crate::merge::{merge_files_report, MergeOptions, MergeStrategy};
        let opts = MergeOptions::default();
        let ours = pom_with(&dep("g", "a", "1")).replace("<project>", "<project");
        let theirs = pom_with(&dep("g", "b", "1"));
        for path in ["pom.xml", "App.csproj"] {
            let r =
                merge_files_report(std::path::Path::new(path), POM, &ours, &theirs, &opts).unwrap();
            let lm = line::merge_lines(POM, &ours, &theirs, &line::Labels::default());
            assert!(!lm.is_clean());
            assert_eq!(r.outcome.text(), lm.text, "{path}");
            assert_eq!(r.outcome.conflicts(), lm.conflicts, "{path}");
            assert!(matches!(r.strategy, MergeStrategy::Line(_)), "{r:?}");
        }
    }

    /// Acceptance: the output keeps the base's indentation (tabs here) and
    /// its entry order (not sorted), with additions where they were made.
    #[test]
    fn output_keeps_base_indentation_and_order() {
        let entry = |g: &str| {
            format!("\t\t<dependency>\n\t\t\t<groupId>{g}</groupId>\n\t\t\t<artifactId>{g}</artifactId>\n\t\t</dependency>\n")
        };
        let doc = |gs: &[&str]| {
            let body: String = gs.iter().map(|g| entry(g)).collect();
            format!("<project>\n\t<dependencies>\n{body}\t</dependencies>\n</project>\n")
        };
        let base = doc(&["z", "m", "a"]);
        let ours = doc(&["n", "z", "m", "b", "a"]);
        let theirs = doc(&["z", "o", "m", "c", "a", "y"]);
        let want = doc(&["n", "z", "o", "m", "b", "c", "a", "y"]);
        assert_eq!(merge(&base, &ours, &theirs), Structured::Clean(want));
    }

    #[test]
    fn layouts_it_cannot_reproduce_are_unsupported() {
        let other = pom_with(&dep("g", "a", "1"));
        for odd in [
            // Two entries on one line.
            POM.replace(
                "    </dependency>\n    <dependency>",
                "    </dependency><dependency>",
            ),
            // The list's end tag shares a line.
            POM.replace(
                "    </dependency>\n  </dependencies>",
                "    </dependency></dependencies>",
            ),
            // A missing artifactId.
            POM.replace("      <artifactId>junit</artifactId>\n", ""),
        ] {
            assert_eq!(merge(POM, &odd, &other), Structured::Unsupported, "{odd}");
        }
        // No list at all.
        let bare = "<project>\n  <a>1</a>\n</project>\n";
        let ours = bare.replace("1", "2");
        assert_eq!(merge(bare, &ours, bare), Structured::Unsupported);
    }

    #[test]
    fn reordered_shared_entries_are_unsupported() {
        let a = dep("org.slf4j", "slf4j-api", "2.0.9");
        let rest = POM.replace(&a, "");
        let moved = rest.replace("  </dependencies>", &format!("{a}  </dependencies>"));
        let other = pom_with(&dep("g", "a", "1"));
        assert_eq!(merge(POM, &moved, &other), Structured::Unsupported);
        assert_eq!(merge(POM, &other, &moved), Structured::Unsupported);
    }

    #[test]
    fn rest_of_file_merges_by_lines() {
        let ours = pom_with(&dep("g", "a", "1")).replace("UTF-8", "utf-8");
        let theirs = pom_with(&dep("g", "b", "1")).replace("<artifactId>app", "<artifactId>app2");
        let want = pom_with(&format!("{}{}", dep("g", "a", "1"), dep("g", "b", "1")))
            .replace("UTF-8", "utf-8")
            .replace("<artifactId>app", "<artifactId>app2");
        assert_eq!(merge(POM, &ours, &theirs), Structured::Clean(want));
        // A conflict outside the lists goes to the line merge.
        let ours = pom_with(&dep("g", "a", "1")).replace("4.0.0", "4.0.1");
        let theirs = pom_with(&dep("g", "b", "1")).replace("4.0.0", "4.0.2");
        assert_eq!(merge(POM, &ours, &theirs), Structured::Unsupported);
    }

    #[test]
    fn every_list_in_the_file_merges() {
        let managed = POM.replace(
            "  <dependencies>",
            "  <dependencyManagement>\n    <dependencies>\n    <dependency>\n      <groupId>x</groupId>\n      <artifactId>bom</artifactId>\n      <version>1</version>\n    </dependency>\n    </dependencies>\n  </dependencyManagement>\n  <dependencies>",
        );
        let ours = managed.replace(
            "<artifactId>bom</artifactId>\n      <version>1",
            "<artifactId>bom</artifactId>\n      <version>2",
        );
        let theirs = managed.replace(
            "  </dependencies>",
            &format!("{}  </dependencies>", dep("g", "a", "1")),
        );
        let r = merge(&managed, &ours, &theirs);
        let want = theirs.replace(
            "<artifactId>bom</artifactId>\n      <version>1",
            "<artifactId>bom</artifactId>\n      <version>2",
        );
        assert_eq!(r, Structured::Clean(want));
        // A list only one side has: the line merge decides.
        assert_eq!(
            merge(POM, &managed, &pom_with(&dep("g", "a", "1"))),
            Structured::Unsupported
        );
    }

    const CSPROJ: &str = "\
<Project Sdk=\"Microsoft.NET.Sdk\">\r
  <PropertyGroup>\r
    <TargetFramework>net8.0</TargetFramework>\r
  </PropertyGroup>\r
  <ItemGroup>\r
    <PackageReference Include=\"Newtonsoft.Json\" Version=\"13.0.3\" />\r
    <PackageReference Include=\"Serilog\" Version=\"3.1.1\" />\r
  </ItemGroup>\r
  <ItemGroup>\r
    <Compile Include=\"a.cs\" />\r
  </ItemGroup>\r
</Project>\r
";

    fn pkg(id: &str, v: &str) -> String {
        format!("    <PackageReference Include=\"{id}\" Version=\"{v}\" />\r\n")
    }

    fn csproj_with(extra: &str) -> String {
        CSPROJ.replacen("  </ItemGroup>", &format!("{extra}  </ItemGroup>"), 1)
    }

    #[test]
    fn package_references_merge_as_a_set() {
        let ours = csproj_with(&pkg("Dapper", "2.1.28"));
        let theirs = csproj_with(&pkg("Polly", "8.2.0"));
        let want = csproj_with(&format!(
            "{}{}",
            pkg("Dapper", "2.1.28"),
            pkg("Polly", "8.2.0")
        ));
        assert_eq!(merge(CSPROJ, &ours, &theirs), Structured::Clean(want));
        let ours = CSPROJ.replace("13.0.3", "13.0.4");
        let theirs = CSPROJ.replace("13.0.3", "13.0.2");
        assert_eq!(
            merge(CSPROJ, &ours, &theirs).clash_key(),
            Some("newtonsoft.json")
        );
        // Ids are case-insensitive: the same package added twice conflicts.
        let ours = csproj_with(&pkg("Dapper", "2.1.28"));
        let theirs = csproj_with(&pkg("dapper", "2.1.24"));
        assert_eq!(merge(CSPROJ, &ours, &theirs).clash_key(), Some("dapper"));
    }

    #[test]
    fn package_reference_with_child_version_and_condition() {
        let multi = "    <PackageReference Include=\"Moq\">\r\n      <Version>4.20.70</Version>\r\n    </PackageReference>\r\n";
        let cond = "    <PackageReference Include=\"Moq\" Condition=\"'$(X)' == 'y'\" Version=\"4.18.0\" />\r\n";
        let want = csproj_with(&format!("{multi}{cond}"));
        assert_eq!(
            merge(CSPROJ, &csproj_with(multi), &csproj_with(cond)),
            Structured::Clean(want)
        );
    }

    #[test]
    fn leading_comments_travel_with_their_entry_and_top_insertions_stay_on_top() {
        let first =
            "    <!-- logging -->\r\n    <PackageReference Include=\"A\" Version=\"1\" />\r\n";
        let theirs = CSPROJ.replacen(
            "    <PackageReference Include=\"Newtonsoft.Json\"",
            &format!("{first}    <PackageReference Include=\"Newtonsoft.Json\""),
            1,
        );
        let ours = csproj_with(&pkg("Z", "1"));
        let want = theirs.replacen(
            "  </ItemGroup>",
            &format!("{}  </ItemGroup>", pkg("Z", "1")),
            1,
        );
        assert_eq!(merge(CSPROJ, &ours, &theirs), Structured::Clean(want));
    }

    const PROPS: &str = "\
<Project>
  <PropertyGroup>
    <ManagePackageVersionsCentrally>true</ManagePackageVersionsCentrally>
  </PropertyGroup>
  <ItemGroup>
    <PackageVersion Include=\"Serilog\" Version=\"3.1.1\" />
    <PackageVersion Include=\"xunit\" Version=\"2.6.6\" />
  </ItemGroup>
</Project>
";

    fn pv(id: &str, v: &str) -> String {
        format!("    <PackageVersion Include=\"{id}\" Version=\"{v}\" />\n")
    }

    fn props_with(extra: &str) -> String {
        PROPS.replacen("  </ItemGroup>", &format!("{extra}  </ItemGroup>"), 1)
    }

    #[test]
    fn package_versions_merge_as_a_set() {
        let ours = props_with(&pv("Dapper", "2.1.28"));
        let theirs = props_with(&pv("Polly", "8.2.0"));
        let want = props_with(&format!(
            "{}{}",
            pv("Dapper", "2.1.28"),
            pv("Polly", "8.2.0")
        ));
        assert_eq!(merge(PROPS, &ours, &theirs), Structured::Clean(want));
        // One side bumps, the other adds.
        let ours = PROPS.replace("3.1.1", "3.1.2");
        let want = props_with(&pv("Polly", "8.2.0")).replace("3.1.1", "3.1.2");
        assert_eq!(merge(PROPS, &ours, &theirs), Structured::Clean(want));
        // The same central version bumped two ways.
        let theirs = PROPS.replace("3.1.1", "4.0.0");
        assert_eq!(
            merge(PROPS, &ours, &theirs),
            Structured::conflict_on("serilog")
        );
        // The same package added twice (ids are case-insensitive).
        let ours = props_with(&pv("Dapper", "2.1.28"));
        let theirs = props_with(&pv("DAPPER", "2.1.24"));
        assert_eq!(
            merge(PROPS, &ours, &theirs),
            Structured::conflict_on("dapper")
        );
        // Removed on one side, bumped on the other.
        let removed = PROPS.replace(&pv("xunit", "2.6.6"), "");
        let bumped = PROPS.replace("2.6.6", "2.7.0");
        assert_eq!(
            merge(PROPS, &removed, &bumped),
            Structured::conflict_on("xunit")
        );
    }

    #[test]
    fn mixed_or_retyped_item_groups_are_not_lists() {
        let other = props_with(&pv("Polly", "8.2.0"));
        // A group mixing item types is no list, and this file has no other.
        let mixed = PROPS.replace(
            "<PackageVersion Include=\"xunit\"",
            "<PackageReference Include=\"xunit\"",
        );
        let ours = mixed.replace("3.1.1", "3.1.2");
        assert_eq!(merge(&mixed, &ours, &mixed), Structured::Unsupported);
        // A group of other items (GlobalPackageReference) is no list either.
        let global = PROPS.replace("PackageVersion", "GlobalPackageReference");
        let ours = global.replace("3.1.1", "3.1.2");
        assert_eq!(merge(&global, &ours, &global), Structured::Unsupported);
        // One side turns the list into PackageReference items: not the same
        // list, so the line merge decides.
        let retyped = PROPS.replace("PackageVersion", "PackageReference");
        assert_eq!(merge(PROPS, &retyped, &other), Structured::Unsupported);
        assert_eq!(merge(PROPS, &other, &retyped), Structured::Unsupported);
    }

    /// Every newly routed file kind takes the structured path for parallel
    /// additions, and gets exactly the line merge's result when malformed.
    #[test]
    fn new_msbuild_files_route_through_xml_deps() {
        use crate::merge::{merge_files_report, MergeOptions, MergeStrategy};
        use std::path::Path;
        let opts = MergeOptions::default();
        let cases = [
            (
                "Directory.Packages.props",
                PROPS.to_string(),
                pv("A", "1"),
                pv("B", "2"),
            ),
            (
                "src/Lib/Lib.fsproj",
                CSPROJ.to_string(),
                pkg("A", "1"),
                pkg("B", "2"),
            ),
            (
                "Legacy.vbproj",
                CSPROJ.to_string(),
                pkg("A", "1"),
                pkg("B", "2"),
            ),
        ];
        for (path, base, a, b) in cases {
            let with =
                |extra: &str| base.replacen("  </ItemGroup>", &format!("{extra}  </ItemGroup>"), 1);
            let (ours, theirs) = (with(&a), with(&b));
            let r = merge_files_report(Path::new(path), &base, &ours, &theirs, &opts).unwrap();
            assert_eq!(r.outcome.text(), with(&format!("{a}{b}")), "{path}");
            assert!(r.outcome.conflicts() == 0, "{path}");
            assert!(matches!(r.strategy, MergeStrategy::Entity), "{path}: {r:?}");

            let bad = ours.replacen("<Project", "<Project<", 1);
            let r = merge_files_report(Path::new(path), &base, &bad, &theirs, &opts).unwrap();
            let lm = line::merge_lines(&base, &bad, &theirs, &line::Labels::default());
            assert!(!lm.is_clean(), "{path}");
            assert_eq!(r.outcome.text(), lm.text, "{path}");
            assert_eq!(r.outcome.conflicts(), lm.conflicts, "{path}");
            assert!(
                matches!(r.strategy, MergeStrategy::Line(_)),
                "{path}: {r:?}"
            );
        }
    }

    #[test]
    fn attributes_parse_strictly() {
        assert_eq!(
            attributes(" Include=\"a\" Version='1' "),
            Some(vec![("Include", "a"), ("Version", "1")])
        );
        assert_eq!(attributes(" Include"), None);
        assert_eq!(attributes(" Include=a"), None);
        assert_eq!(attributes(" Include=\"a"), None);
    }
}
