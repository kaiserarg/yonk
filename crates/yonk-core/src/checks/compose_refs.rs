//! A Docker Compose `depends_on`, network or volume the other side removed
//! (bead yonk-qwbww).
//!
//! One side deletes the service `db`, the other adds `depends_on: [db]` to a
//! service. The two edits don't touch, so the merge is clean, but Compose
//! rejects the file. The same goes for a top-level network or named volume.
//! Each is a [`FindingKind::BrokenReference`] with the lost name as the
//! symbol.
//!
//! Only the main Compose files count (`compose.yaml`, `docker-compose.yml`):
//! a variant such as `docker-compose.dev.yml` is partial by design. A line
//! scanner reads them; whatever it can't read with certainty gives no
//! finding. Before anything is reported, all four versions must also be YAML
//! that the structural reader (`structured/yaml.rs`) accepts, and neither
//! another YAML file of the merge nor an unchanged override file may mention
//! the name outside a comment.

use super::{
    is_yaml_path, yaml_quoted, yaml_split_key, yaml_uncommented, FileVersions, Finding,
    FindingKind, MergeSide, RepoFiles, BASE, MAX_FILE_BYTES,
};
use crate::structured::{yaml, Structured};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

const NAMES: [&str; 4] = [
    "compose.yml",
    "compose.yaml",
    "docker-compose.yml",
    "docker-compose.yaml",
];
const OVERRIDES: [&str; 4] = [
    "compose.override.yml",
    "compose.override.yaml",
    "docker-compose.override.yml",
    "docker-compose.override.yaml",
];

/// A line that is neither blank nor a comment: its column and its text from
/// there, without trailing space.
type Line<'a> = (usize, &'a str);

/// A key of a block map, the rest of its line, and the lines below it.
struct Entry<'l, 'a> {
    key: &'a str,
    value: &'a str,
    body: &'l [Line<'a>],
}

impl Entry<'_, '_> {
    /// The value on the key's own line, without a comment.
    fn inline(&self) -> &str {
        yaml_uncommented(self.value)
    }

    /// Whether the value is a block map with `key`; `None` if unreadable.
    fn has(&self, key: &str) -> Option<bool> {
        if !self.inline().is_empty() {
            return None;
        }
        Some(entries(self.body)?.iter().any(|e| e.key == key))
    }
}

/// What can be removed: an entry of one of these top-level maps.
#[derive(Clone, Copy, PartialEq)]
enum Section {
    Services,
    Networks,
    Volumes,
}

impl Section {
    const ALL: [Self; 3] = [Self::Services, Self::Networks, Self::Volumes];

    /// The top-level key.
    fn key(self) -> &'static str {
        match self {
            Self::Services => "services",
            Self::Networks => "networks",
            Self::Volumes => "volumes",
        }
    }

    /// The key of a service that refers to an entry of this section.
    fn field(self) -> &'static str {
        match self {
            Self::Services => "depends_on",
            Self::Networks => "networks",
            Self::Volumes => "volumes",
        }
    }

    fn noun(self) -> &'static str {
        match self {
            Self::Services => "service",
            Self::Networks => "network",
            Self::Volumes => "volume",
        }
    }
}

/// The findings of one Compose file, and the names in them that no other
/// file read so far mentions.
struct Pending<'f> {
    path: &'f str,
    findings: Vec<Finding>,
    names: HashSet<String>,
}

/// Push a finding onto `out` for each service, network or volume that one
/// side removed from a Compose file while the other side added a use of it.
pub(super) fn run(files: &[FileVersions], repo: Option<&dyn RepoFiles>, out: &mut Vec<Finding>) {
    let mut pending: Vec<Pending> = Vec::new();
    for f in files {
        if !NAMES.contains(&split_path(f.path).1) || !both_changed(f) {
            continue;
        }
        // `None`: something in the file can't be read with certainty.
        let findings = check_file(f).unwrap_or_default();
        // The strict reader costs a parse, so it runs only for a file with
        // something to report.
        if findings.is_empty() || !versions(f).into_iter().all(is_readable) {
            continue;
        }
        let mut names = findings.iter().map(|x| x.symbol.clone()).collect();
        for other in files {
            if other.path != f.path && is_yaml_path(other.path) {
                drop_defined(other.path, other.merged, &mut names);
            }
        }
        if !names.is_empty() {
            pending.push(Pending {
                path: f.path,
                findings,
                names,
            });
        }
    }
    if pending.is_empty() {
        return;
    }
    if let Some(repo) = repo {
        drop_overridden(files, repo, &mut pending);
    }
    for p in pending {
        let names = p.names;
        let kept = p.findings.into_iter();
        out.extend(kept.filter(|x| names.contains(&x.symbol)));
    }
}

/// The directory of `path`, with its slash, and the file name.
fn split_path(path: &str) -> (&str, &str) {
    let name = path.rsplit('/').next().unwrap_or(path);
    (path.strip_suffix(name).unwrap_or(""), name)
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

/// Whether `text` is in the subset of YAML that the structural merge reads:
/// no anchors, duplicate keys, tabs or conflict markers.
fn is_readable(text: &str) -> bool {
    let text = match text.ends_with('\n') {
        true => Cow::Borrowed(text),
        false => Cow::Owned(format!("{text}\n")),
    };
    matches!(yaml::merge(&text, &text, &text), Structured::Clean(_))
}

/// Remove from `names` each one that is a word of `text` outside a comment,
/// and all of them if it is a Compose file with the word `include`. A word is
/// enough: a definition may be in flow style (`services: {db: {image: pg}}`)
/// or span lines, and a mere mention only costs a finding.
fn drop_defined(path: &str, text: &str, names: &mut HashSet<String>) {
    let compose = yaml::is_compose_name(split_path(path).1);
    for line in text.lines() {
        let code = yaml_uncommented(line);
        // After a quote, the `#` may be part of a string.
        let code = if code.contains(['"', '\'']) {
            line
        } else {
            code
        };
        for word in code.split(|c| !is_name_char(c)) {
            if compose && word == "include" {
                names.clear();
            }
            names.remove(word);
            if names.is_empty() {
                return;
            }
        }
    }
}

/// [`drop_defined`] for the unchanged override files, which Compose reads
/// together with the main file.
fn drop_overridden(files: &[FileVersions], repo: &dyn RepoFiles, pending: &mut [Pending]) {
    let mut wanted = Vec::new();
    let mut owners = Vec::new();
    for (i, p) in pending.iter().enumerate() {
        let dir = split_path(p.path).0;
        for name in OVERRIDES {
            let path = format!("{dir}{name}");
            if !files.iter().any(|f| f.path == path) {
                wanted.push(path);
                owners.push(i);
            }
        }
    }
    if wanted.is_empty() {
        return;
    }
    for ((path, owner), text) in wanted.iter().zip(owners).zip(repo.read(&wanted)) {
        if let (Some(text), Some(p)) = (text, pending.get_mut(owner)) {
            drop_defined(path, &text, &mut p.names);
        }
    }
}

fn check_file(f: &FileVersions) -> Option<Vec<Finding>> {
    let lines = [lines(f.base)?, lines(f.ours)?, lines(f.theirs)?];
    let [base, ours, theirs] = &lines;
    let docs = [document(base)?, document(ours)?, document(theirs)?];

    // The names exactly one side removed, with that side.
    let mut removed: Vec<(Section, MergeSide, HashSet<&str>)> = Vec::new();
    for kind in Section::ALL {
        let [Some(b), Some(o), Some(t)] = docs.each_ref().map(|d| section(d, kind)) else {
            continue;
        };
        let (ours, theirs) = (by_name(&o), by_name(&t));
        for (side, removing, adding) in [
            (MergeSide::Ours, &ours, &theirs),
            (MergeSide::Theirs, &theirs, &ours),
        ] {
            let names: HashSet<&str> = b
                .iter()
                .filter(|e| !removing.contains_key(e.key))
                .filter(|e| {
                    let kept = adding.get(e.key);
                    kept.is_some_and(|k| defined_here(kind, e) && defined_here(kind, k))
                })
                .map(|e| e.key)
                .collect();
            if !names.is_empty() {
                removed.push((kind, side, names));
            }
        }
    }
    if removed.is_empty() {
        return None;
    }

    let merged = self::lines(f.merged)?;
    let merged = document(&merged)?;
    let services = section(&merged, Section::Services)?;
    let mut found = Vec::new();
    for (kind, side, mut names) in removed {
        let Some(now) = section(&merged, kind) else {
            continue;
        };
        for e in &now {
            names.remove(e.key);
        }
        if names.is_empty() {
            continue;
        }
        let [before, removing, adding] = [BASE, side.version(), side.other().version()]
            .map(|v| section(docs.get(v)?, Section::Services));
        let (before, removing, adding) = (before?, removing?, adding?);
        // A use the removing side left behind: that side was broken already.
        let left: Option<Vec<_>> = removing.iter().map(|s| refs(s, kind)).collect();
        let Some(left) = left else { continue };
        for name in left.iter().flat_map(|r| r.keys()) {
            names.remove(name);
        }
        let (before, adding) = (by_name(&before), by_name(&adding));
        for service in &services {
            let Some(added) = added_refs(kind, service, &before, &adding) else {
                continue;
            };
            for name in added {
                // One finding per name, for the first service that uses it.
                if !names.remove(name) {
                    continue;
                }
                let (noun, user) = (kind.noun(), service.key);
                let used = match kind {
                    Section::Services => "a `depends_on`",
                    Section::Networks | Section::Volumes => "a use",
                };
                found.push(Finding {
                    path: Some(f.path.to_string()),
                    kind: FindingKind::BrokenReference,
                    symbol: name.to_string(),
                    side: Some(side),
                    message: format!(
                        "{} removed the {noun} `{name}`, but {} added {used} of it to `{user}`",
                        side.name(),
                        side.other().name(),
                    ),
                });
            }
        }
    }
    Some(found)
}

/// Whether `entry` of the section `kind` is certainly defined by this file
/// alone, so that Compose has no such name without it.
fn defined_here(kind: Section, entry: &Entry) -> bool {
    match kind {
        Section::Services => {
            entry.has("extends") == Some(false)
                && (entry.has("image") == Some(true) || entry.has("build") == Some(true))
        }
        // The network `default` always exists.
        Section::Networks if entry.key == "default" => false,
        Section::Networks | Section::Volumes => {
            (entry.inline() == "{}" && entry.body.is_empty())
                || entry.has("external") == Some(false)
        }
    }
}

/// The names that the merged `service` certainly requires, because the
/// adding side added them. `None` if any version can't be read.
fn added_refs<'a>(
    kind: Section,
    service: &Entry<'_, 'a>,
    before: &HashMap<&str, &Entry>,
    adding: &HashMap<&str, &Entry>,
) -> Option<Vec<&'a str>> {
    let adder = adding.get(service.key)?;
    if service.has("extends")? || adder.has("extends")? {
        return None;
    }
    let now = refs(service, kind)?;
    let added = refs(adder, kind)?;
    let old = match before.get(service.key) {
        Some(s) => refs(s, kind)?,
        None => HashMap::new(),
    };
    let is_new = |name: &str| added.get(name) == Some(&true) && !old.contains_key(name);
    let required = now.into_iter().filter(|(_, required)| *required);
    Some(required.map(|(n, _)| n).filter(|n| is_new(n)).collect())
}

fn is_item(text: &str) -> bool {
    text == "-" || text.starts_with("- ")
}

/// The lines of a Compose file, or `None` for a template. A `#` line of a
/// block scalar is dropped too; nothing here reads those.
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

/// The top-level entries; `None` if unreadable or if the file includes
/// others, which may define anything.
fn document<'l, 'a>(lines: &'l [Line<'a>]) -> Option<Vec<Entry<'l, 'a>>> {
    let doc = entries(lines)?;
    (!doc.iter().any(|e| e.key == "include")).then_some(doc)
}

/// The entries of the block map that `lines` are; `None` if they are not
/// one, or repeat a key.
fn entries<'l, 'a>(lines: &'l [Line<'a>]) -> Option<Vec<Entry<'l, 'a>>> {
    let mut found = Vec::new();
    let Some(&(level, _)) = lines.first() else {
        return Some(found);
    };
    let mut seen = HashSet::new();
    let mut rest = lines;
    while let Some((&(column, text), after)) = rest.split_first() {
        let (Some(key), value) = yaml_split_key(text) else {
            return None;
        };
        if column != level || is_item(text) || !seen.insert(key) {
            return None;
        }
        // A list may start in the column of its key.
        let below = after
            .iter()
            .take_while(|(c, t)| *c > level || (*c == level && is_item(t)))
            .count();
        let (body, next) = after.split_at(below);
        found.push(Entry { key, value, body });
        rest = next;
    }
    Some(found)
}

/// The entries of a top-level section. Without the key, or with an empty
/// value, there are no networks or volumes; services there must be.
fn section<'l, 'a>(doc: &[Entry<'l, 'a>], kind: Section) -> Option<Vec<Entry<'l, 'a>>> {
    let optional = kind != Section::Services;
    let Some(entry) = doc.iter().find(|e| e.key == kind.key()) else {
        return optional.then(Vec::new);
    };
    match entry.inline() {
        "" => {
            let found = entries(entry.body)?;
            found.iter().all(|e| is_name(e.key)).then_some(found)
        }
        "{}" | "null" | "~" if optional && entry.body.is_empty() => Some(Vec::new()),
        _ => None,
    }
}

fn by_name<'e, 'l, 'a>(section: &'e [Entry<'l, 'a>]) -> HashMap<&'a str, &'e Entry<'l, 'a>> {
    section.iter().map(|e| (e.key, e)).collect()
}

fn is_name(text: &str) -> bool {
    !text.is_empty() && text.chars().all(is_name_char)
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')
}

/// The entries of the section `kind` that `service` refers to, each with
/// whether it is certainly required. `None` if they can't all be read.
fn refs<'a>(service: &Entry<'_, 'a>, kind: Section) -> Option<HashMap<&'a str, bool>> {
    if !service.inline().is_empty() {
        return None;
    }
    let mut found = HashMap::new();
    let fields = entries(service.body)?;
    let Some(field) = fields.iter().find(|e| e.key == kind.field()) else {
        return Some(found);
    };
    if field.inline().starts_with('[') {
        for text in flow_items(field)? {
            found.extend(short_ref(kind, text)?.map(|name| (name, true)));
        }
        return Some(found);
    }
    if !field.inline().is_empty() {
        return None;
    }
    if field.body.first().is_some_and(|(_, text)| is_item(text)) {
        for item in block_items(field.body)? {
            let name = match item.as_slice() {
                [(_, text)] if yaml_split_key(text).0.is_none() => short_ref(kind, text)?,
                _ if kind == Section::Volumes => long_volume(&item)?,
                _ => return None,
            };
            found.extend(name.map(|name| (name, true)));
        }
        return Some(found);
    }
    for e in entries(field.body)? {
        if !is_name(e.key) {
            return None;
        }
        let required = match kind {
            Section::Services => e.inline().is_empty() && is_required(&e)?,
            Section::Networks => match e.inline() {
                "" | "null" | "~" => true,
                value if value.starts_with('{') => true,
                _ => return None,
            },
            Section::Volumes => return None,
        };
        found.insert(e.key, required);
    }
    Some(found)
}

/// Whether an entry of a `depends_on` map has no `required:` but `true`.
fn is_required(entry: &Entry) -> Option<bool> {
    let fields = entries(entry.body)?;
    let required = fields.iter().find(|e| e.key == "required");
    Some(required.map_or(true, |e| e.inline() == "true" && e.body.is_empty()))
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
        let item = text.strip_prefix("- ").filter(|_| column == level)?;
        let item = item.trim_start();
        items.push(vec![(column + text.len() - item.len(), item)]);
    }
    Some(items)
}

/// The items of a flow list (`[a, b]`), which may span lines.
fn flow_items<'a>(field: &Entry<'_, 'a>) -> Option<Vec<&'a str>> {
    let first = yaml_uncommented(field.value).strip_prefix('[')?;
    let below = field.body.iter().map(|&(_, text)| yaml_uncommented(text));
    let mut pieces = std::iter::once(first).chain(below);
    let mut items = Vec::new();
    // Whether the last line ended inside an item.
    let mut open = false;
    loop {
        let piece = pieces.next()?;
        let (text, closed) = match piece.split_once(']') {
            Some((text, "")) => (text, true),
            Some(_) => return None,
            None => (piece, false),
        };
        for (i, item) in text.split(',').map(str::trim).enumerate() {
            if i > 0 {
                open = false;
            }
            if !item.is_empty() {
                if open {
                    return None; // one item over two lines
                }
                items.push(item);
                open = true;
            }
        }
        if closed {
            return pieces.next().is_none().then_some(items);
        }
    }
}

/// The text of a scalar on one line, quoted or not; `None` for an escape,
/// an alias, a tag or a flow collection.
fn scalar(text: &str) -> Option<&str> {
    let Some((content, after)) = yaml_quoted(text) else {
        let text = yaml_uncommented(text);
        return (!text.starts_with(|c| "&*!|>{}[]%@`".contains(c))).then_some(text);
    };
    let closed = text.len() >= content.len() + 2;
    let plain = !content.contains(['\\', '\'']);
    (closed && plain && yaml_uncommented(after).is_empty()).then_some(content)
}

/// The name an item in short form refers to: `Some(None)` if none, `None`
/// if it can't be read.
fn short_ref(kind: Section, text: &str) -> Option<Option<&str>> {
    let text = scalar(text)?;
    if kind != Section::Volumes {
        return is_name(text).then_some(Some(text));
    }
    // `name:/path[:mode]`, or a path of the host instead of the name.
    let (source, target) = match text.split_once(':') {
        Some((source, _)) => (source, true),
        None => (text, false),
    };
    if source.contains('$') {
        return None;
    }
    if !target || source.starts_with(['/', '.', '~']) || source.len() == 1 {
        return Some(None); // one letter: a Windows drive
    }
    is_name(source).then_some(Some(source))
}

/// [`short_ref`] for a volume in long form (`type:`, `source:`).
fn long_volume<'a>(item: &[Line<'a>]) -> Option<Option<&'a str>> {
    let fields = entries(item)?;
    let get = |key: &str| {
        let field = fields.iter().find(|e| e.key == key)?;
        scalar(field.value).filter(|_| field.body.is_empty())
    };
    match get("type")? {
        "volume" => {
            let source = get("source")?;
            is_name(source).then_some(Some(source))
        }
        "bind" | "tmpfs" | "npipe" | "cluster" | "image" => Some(None),
        _ => None,
    }
}
