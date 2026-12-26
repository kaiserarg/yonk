//! A Docker Compose `depends_on`, network or volume the other side removed
//! (bead yonk-qwbww), and a workflow step (bead yonk-1lp83.201) or an `extends`
//! in another file (bead yonk-1lp83.378) that names a service the other side
//! renamed or removed.
//!
//! # Inside a Compose file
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
//!
//! # In a workflow
//!
//! One side renames the service `db` of the Compose file at the root, the
//! other adds the step `docker compose up -d db`. The merge is clean, but the
//! step stops with "no such service: db" (`exec`: not running). Reported, in
//! the workflow, for `up`, `run`, `exec`, `build`, `logs` and `restart` of
//! `docker compose` and `docker-compose`, when all of this holds:
//!
//! - The adding side and the merge have a command that certainly names the
//!   service and certainly runs at the root ([`steps_of`], [`commands`]), and
//!   that side has more of them than base.
//! - No workflow names the service in a script with `compose` on the removing
//!   side, be it one the merge changed or an unchanged one: that side was
//!   broken already.
//! - No other YAML file of the merge but a workflow mentions the name.
//! - No unchanged Compose file, in any directory, mentions it or has the word
//!   `include`. A YAML file counts as one if its path contains `compose`
//!   (`infra/compose-dev.yml`, `compose/db.yml`) or it has a top-level
//!   `services` key (`infra/stack.yml`).
//! - The root has no second main Compose file, and no `.env` with `COMPOSE_`.
//!
//! The unchanged files come from [`RepoFiles::files_under`], asked only once
//! there is something to report. Without a repository only the merge's own files
//! are known.
//!
//! Still missed, always on the side of silence:
//!
//! - Commands with an option before the subcommand (`-f`, `-p`,
//!   `--profile`), or with one after it that takes its value as the next word
//!   (`up -t 5 db`) or isn't in [`flags`]; also `logs -f`.
//! - Pipes, background commands, `>` blocks, plain scalars over several lines,
//!   and every script with control flow, `cd`, `||`, a heredoc or a word such
//!   as `test` ([`GIVE_UP`]), even as an argument (`npm test`).
//! - Everything, when the tree can't be fully listed (it has a submodule, or a
//!   changed file is in conflict or not UTF-8, such as an image), or when an
//!   unchanged YAML file can't be read (such as one with a space in its path).
//! - Compose projects in a subdirectory, and scripts and Makefiles that a step
//!   calls.
//!
//! Not seen, so a finding ignores it: an unchanged Compose file without a YAML
//! extension, or one with neither `compose` in its path nor a top-level
//! `services` key. Compose doesn't read either for a command at the root unless
//! `COMPOSE_FILE` names it outside the workflow and the root `.env`. Nor is it
//! known what an earlier step's script or action writes.
//!
//! # In `extends` of another file
//!
//! One side renames the service `db` of `compose.yml`, the other adds
//! `extends: {file: compose.yml, service: db}` to a service in `c2.yml`. The
//! merge is clean, but Compose stops with "service "db" not found in
//! compose.yml". `extends` reads that one file, so the target is certain
//! whatever either file is called, and no other file can define the service.
//! Reported, in the file with the `extends`, when all of this holds:
//!
//! - `file` is a plain relative path to another file of the merge, and the
//!   service was removed there by one side only ([`lost_services`]).
//! - The other side added the `extends`, and the merge still has it.
//! - The removing side has no `extends` of the service in a file of the merge,
//!   and none that can't be read: that side was broken already.
//! - Both files can be read with certainty in every version: no anchor, no
//!   template (`{{`, `{%`), and no `include` in the target.
//!
//! A relative path starts at the file's own directory, or at the project's if
//! the file is one of several `-f` options. So a file in a subdirectory counts
//! only with the name of a main Compose file, which is a project of its own.
//! One at the root is taken to belong to a project at the root.
//!
//! Still missed, always on the side of silence:
//!
//! - `extends` of a service in the same file, with or without `file`.
//! - A target that one side deleted, or that is left with `services: {}`.
//! - A lost service without `image` or `build`, and a target where a service
//!   has `extends` itself or is in flow style.
//! - Files such as `a/dev.yml` that extend a service from a subdirectory.
//! - A file with an `extends` that can't be read, such as one with a variable
//!   as `service`, a flow map over several lines, or `{{`.

use super::{
    is_yaml_block_header, is_yaml_path, yaml_quoted, yaml_split_key, yaml_uncommented,
    FileVersions, Finding, FindingKind, MergeSide, RepoFiles, BASE, MAX_FILE_BYTES,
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
/// side removed from a Compose file while the other side added a use of it,
/// there, in a workflow or in `extends` of another file.
pub(super) fn run(files: &[FileVersions], repo: Option<&dyn RepoFiles>, out: &mut Vec<Finding>) {
    uses_in_compose(files, repo, out);
    uses_in_workflows(files, repo, out);
    uses_in_extends(files, out);
}

fn uses_in_compose(files: &[FileVersions], repo: Option<&dyn RepoFiles>, out: &mut Vec<Finding>) {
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
                let compose = yaml::is_compose_name(split_path(other.path).1);
                drop_defined(other.merged, compose, &mut names);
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
/// and all of them if it is a `compose` file with the word `include`. A word is
/// enough: a definition may be in flow style (`services: {db: {image: pg}}`)
/// or span lines, and a mere mention only costs a finding.
fn drop_defined(text: &str, compose: bool, names: &mut HashSet<String>) {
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
            let compose = yaml::is_compose_name(split_path(path).1);
            drop_defined(&text, compose, &mut p.names);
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

/// A service that `remover` renamed or removed.
struct Lost<'a> {
    name: &'a str,
    remover: MergeSide,
    renamed_to: Option<&'a str>,
}

impl Lost<'_> {
    /// What the remover did to the Compose file `compose`, for a message.
    fn change(&self, compose: &str) -> String {
        let name = self.name;
        match self.renamed_to {
            Some(new) => format!("renamed the service `{name}` to `{new}` in {compose}"),
            None => format!("removed the service `{name}` from {compose}"),
        }
    }
}

/// Push a finding for each service of the root Compose file that one side
/// lost while the other added a workflow step that names it.
fn uses_in_workflows(files: &[FileVersions], repo: Option<&dyn RepoFiles>, out: &mut Vec<Finding>) {
    let workflows: Vec<&FileVersions> = files.iter().filter(|f| is_workflow(f.path)).collect();
    if workflows.is_empty() {
        return;
    }
    let mut roots = files
        .iter()
        .filter(|f| NAMES.contains(&f.path) && !f.merged.is_empty());
    // With two of them, Compose picks one.
    let (Some(compose), None) = (roots.next(), roots.next()) else {
        return;
    };
    let lost = lost_services(compose).unwrap_or_default();

    let mut found: Vec<(&FileVersions, Finding)> = Vec::new();
    for w in &workflows {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let adder = versions(w)[side.other().version()];
            let named = |l: &&Lost| {
                l.remover == side && adder.contains(l.name) && w.merged.contains(l.name)
            };
            let named: Vec<&Lost> = lost.iter().filter(named).collect();
            if named.is_empty() || adder == w.base {
                continue;
            }
            let [Some(before), Some(added), Some(now)] = [w.base, adder, w.merged].map(steps_of)
            else {
                continue;
            };
            let [old, new, merged] = [&before, &added, &now].map(|s| certain_uses(s));
            for l in named {
                if mentions(&added, l.name) <= mentions(&before, l.name) {
                    continue;
                }
                let count = |uses: &[Use], u: &Use| uses.iter().filter(|x| *x == u).count();
                let user = merged
                    .iter()
                    .find(|u| u.service == l.name && count(&new, u) > count(&old, u));
                if let Some(user) = user {
                    found.push((w, broken_step(w.path, compose.path, l, user)));
                }
            }
        }
    }
    // A mention the removing side left behind: that side was broken already.
    found.retain(|(_, x)| {
        workflows.iter().all(|w| {
            let text = x.side.map_or("", |side| versions(w)[side.version()]);
            !still_named(text, &x.symbol)
        })
    });
    // The strict reader costs a parse, so it comes late.
    if found.is_empty() || !versions(compose).into_iter().all(is_readable) {
        return;
    }
    let readable = |t: &str| t.is_empty() || is_readable(t);
    found.retain(|(w, _)| versions(w).into_iter().all(readable));
    let mut names = found.iter().map(|(_, x)| x.symbol.clone()).collect();
    if drop_elsewhere(compose.path, files, repo, &mut names).is_some() {
        let kept = found.into_iter().map(|(_, x)| x);
        out.extend(kept.filter(|x| names.contains(&x.symbol)));
    }
}

fn broken_step(path: &str, compose: &str, lost: &Lost, user: &Use) -> Finding {
    let (name, side) = (lost.name, lost.remover);
    let change = lost.change(compose);
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::BrokenReference,
        symbol: name.to_string(),
        side: Some(side),
        message: format!(
            "{} {change}, but {} added `{} {} {name}` to the job `{}`",
            side.name(),
            side.other().name(),
            user.program,
            user.subcommand,
            user.job,
        ),
    }
}

/// An `extends` with a `file`.
#[derive(PartialEq)]
struct Extends<'a> {
    /// The service that has it.
    user: &'a str,
    /// The path of the file in the repository; `None` if that isn't certain.
    target: Option<String>,
    service: &'a str,
}

/// Push a finding for each service that one side lost from a file while the
/// other added an `extends` of it to another file.
fn uses_in_extends(files: &[FileVersions], out: &mut Vec<Finding>) {
    let mut lost: HashMap<&str, Vec<Lost>> = HashMap::new();
    let mut certain: HashMap<&str, bool> = HashMap::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        // Only the text is looked at until both kinds of change are there.
        let adder = |f: &FileVersions| versions(f)[side.other().version()].contains("extends");
        let changed = |f: &FileVersions, by: MergeSide| versions(f)[by.version()] != f.base;
        let users: Vec<&FileVersions> = files
            .iter()
            .filter(|f| is_yaml_path(f.path) && !is_workflow(f.path) && changed(f, side.other()))
            .filter(|f| adder(f) && f.merged.contains("extends"))
            .collect();
        if users.is_empty() {
            continue;
        }
        let targets: HashMap<&str, &FileVersions> = files
            .iter()
            .filter(|f| is_yaml_path(f.path) && changed(f, side) && f.base.contains("services"))
            .map(|f| (f.path, f))
            .collect();
        for f in users {
            if !targets.keys().any(|path| *path != f.path) {
                continue;
            }
            for (target, user, name) in added_extends(f, side.other()) {
                let Some(compose) = targets.get(target.as_str()).filter(|t| t.path != f.path)
                else {
                    continue;
                };
                let lost = lost
                    .entry(compose.path)
                    .or_insert_with(|| lost_services(compose).unwrap_or_default());
                let is_it = |l: &&Lost| l.name == name && l.remover == side;
                let Some(l) = lost.iter().find(is_it) else {
                    continue;
                };
                let broken = |g: &FileVersions| {
                    let text = versions(g)[side.version()];
                    g.path != compose.path
                        && is_yaml_path(g.path)
                        && still_extended(g.path, text, compose.path, name)
                };
                if files.iter().any(broken) {
                    continue;
                }
                // The strict reader costs a parse, so it comes last.
                let is_certain = |f: &FileVersions| {
                    let plain = |t: &str| {
                        t.is_empty()
                            || (t.len() <= MAX_FILE_BYTES && !t.contains("{{") && is_readable(t))
                    };
                    versions(f).into_iter().all(plain)
                };
                let both = [*compose, f];
                if !both
                    .into_iter()
                    .all(|f| *certain.entry(f.path).or_insert_with(|| is_certain(f)))
                {
                    continue;
                }
                out.push(Finding {
                    path: Some(f.path.to_string()),
                    kind: FindingKind::BrokenReference,
                    symbol: name.to_string(),
                    side: Some(side),
                    message: format!(
                        "{} {}, but {} added an `extends` of it to `{user}`",
                        side.name(),
                        l.change(compose.path),
                        side.other().name(),
                    ),
                });
            }
        }
    }
}

/// The target, user and service of each `extends` in the merged `f` that
/// `adder` added: one for each target and service. None if `f` can't be read.
fn added_extends<'a>(f: &FileVersions<'a>, adder: MergeSide) -> Vec<(String, &'a str, &'a str)> {
    let texts = [f.base, versions(f)[adder.version()], f.merged];
    let [Some(old), Some(new), Some(now)] = texts.map(|t| extends_of(f.path, t)) else {
        return Vec::new();
    };
    let count = |uses: &[Extends], u: &Extends| {
        let same = |x: &&Extends| x.target == u.target && x.service == u.service;
        uses.iter().filter(same).count()
    };
    let mut seen = HashSet::new();
    now.into_iter()
        .filter(|u| new.contains(u) && !old.contains(u) && count(&new, u) > count(&old, u))
        .filter_map(|u| Some((u.target?, u.user, u.service)))
        .filter(|(target, _, service)| seen.insert((target.clone(), *service)))
        .collect()
}

/// Whether the file `path` may have an `extends` of `service` in `target`.
fn still_extended(path: &str, text: &str, target: &str, service: &str) -> bool {
    let is_it = |u: &Extends| {
        u.service == service && u.target.as_deref().map_or(true, |found| found == target)
    };
    text.contains("extends")
        && text.contains(service)
        && extends_of(path, text).map_or(true, |uses| uses.iter().any(is_it))
}

/// Every `extends` with a `file` in the Compose file `path`; `None` if they
/// can't all be read.
fn extends_of<'a>(path: &str, text: &'a str) -> Option<Vec<Extends<'a>>> {
    let mut found = Vec::new();
    if text.trim().is_empty() {
        return Some(found);
    }
    if text.len() > MAX_FILE_BYTES || text.contains("{{") {
        return None;
    }
    let lines = lines(text)?;
    let doc = document(&lines)?;
    let Some(services) = field(&doc, "services") else {
        return Some(found);
    };
    match services.inline() {
        "" => {}
        "{}" | "null" | "~" if services.body.is_empty() => return Some(found),
        _ => return None,
    }
    for service in entries(services.body)? {
        if !service.inline().is_empty() || !is_name(service.key) {
            return None;
        }
        let fields = entries(service.body)?;
        if field(&fields, "<<").is_some() {
            return None;
        }
        let Some(extends) = field(&fields, "extends") else {
            continue;
        };
        if let Some((file, name)) = extends_value(extends)? {
            found.push(Extends {
                user: service.key,
                target: extends_target(path, file),
                service: name,
            });
        }
    }
    Some(found)
}

/// The `file` and `service` of an `extends`: `Some(None)` without a `file`,
/// `None` if it can't be read.
fn extends_value<'a>(extends: &Entry<'_, 'a>) -> Option<Option<(&'a str, &'a str)>> {
    let inline = yaml_uncommented(extends.value);
    let pairs: Vec<(&str, &str)> = if inline.is_empty() {
        let fields = entries(extends.body)?;
        if fields.iter().any(|e| !e.body.is_empty()) {
            return None;
        }
        fields.iter().map(|e| (e.key, e.value)).collect()
    } else if !extends.body.is_empty() {
        return None;
    } else if let Some(map) = inline.strip_prefix('{') {
        let pair = |piece: &'a str| match yaml_split_key(piece.trim()) {
            (Some(key), value) => Some((key, value)),
            _ => None,
        };
        let pieces = map.strip_suffix('}')?.split(',');
        pieces.map(pair).collect::<Option<_>>()?
    } else {
        // `extends: db`, a service of the same file.
        return is_name(scalar(inline)?).then_some(None);
    };
    let (mut file, mut service) = (None, None);
    for (key, value) in pairs {
        let slot = match key {
            "file" => &mut file,
            "service" => &mut service,
            _ => return None,
        };
        if slot.replace(scalar(value)?).is_some() {
            return None;
        }
    }
    let service = service.filter(|name| is_name(name))?;
    Some(file.map(|file| (file, service)))
}

/// The path in the repository that `file` in an `extends` of the file `user`
/// means; `None` unless that is certain.
fn extends_target(user: &str, file: &str) -> Option<String> {
    let (dir, name) = split_path(user);
    let plain = file.chars().all(|c| is_name_char(c) || c == '/') && is_yaml_path(file);
    if !plain || !(dir.is_empty() || NAMES.contains(&name)) {
        return None;
    }
    let mut parts: Vec<&str> = dir.split_terminator('/').collect();
    let mut named = false;
    for part in file.split('/') {
        match part {
            "" => return None,
            "." => {}
            ".." if named => return None,
            ".." => {
                parts.pop()?;
            }
            _ => {
                named = true;
                parts.push(part);
            }
        }
    }
    Some(parts.join("/"))
}

fn is_workflow(path: &str) -> bool {
    path.strip_prefix(".github/workflows/")
        .is_some_and(|name| !name.contains('/') && is_yaml_path(name))
}

/// The services that exactly one side removed from the file and that the
/// merge lacks. `None` if a version can't be read with certainty.
fn lost_services<'a>(f: &FileVersions<'a>) -> Option<Vec<Lost<'a>>> {
    let texts = versions(f);
    let usable = |t: &&str| !t.is_empty() && t.len() <= MAX_FILE_BYTES;
    if f.ours == f.theirs || !texts.iter().all(usable) {
        return None;
    }
    let [base, ours, theirs, merged] = texts.map(lines);
    let (base, ours, theirs, merged) = (base?, ours?, theirs?, merged?);
    let services = |lines| section(&document(lines)?, Section::Services);
    let (base, merged) = (services(&base)?, services(&merged)?);
    let (ours, theirs) = (services(&ours)?, services(&theirs)?);
    let extends = |s: &[Entry]| s.iter().any(|e| e.has("extends") != Some(false));

    let (old, now) = (by_name(&base), by_name(&merged));
    let mut lost = Vec::new();
    for (remover, removing, adding) in [
        (MergeSide::Ours, &ours, &theirs),
        (MergeSide::Theirs, &theirs, &ours),
    ] {
        let (left, kept) = (by_name(removing), by_name(adding));
        let gone: Vec<&Entry> = base.iter().filter(|e| !left.contains_key(e.key)).collect();
        if gone.is_empty() || extends(removing) || extends(&merged) {
            continue;
        }
        let new: Vec<&Entry> = removing
            .iter()
            .filter(|e| !old.contains_key(e.key))
            .collect();
        let renamed_to = match (gone.as_slice(), new.as_slice()) {
            ([a], [b]) if a.inline() == b.inline() && a.body == b.body => Some(b.key),
            _ => None,
        };
        let here = |e: &Entry| defined_here(Section::Services, e);
        for e in gone {
            if here(e) && kept.get(e.key).is_some_and(|k| here(k)) && !now.contains_key(e.key) {
                lost.push(Lost {
                    name: e.key,
                    remover,
                    renamed_to,
                });
            }
        }
    }
    Some(lost)
}

/// Whether a file may be read by Compose, going by its path alone:
/// `infra/compose-dev.yml`, `my.compose.yml`, `compose/db.yml`.
fn may_be_compose(path: &str) -> bool {
    is_yaml_path(path) && path.to_ascii_lowercase().contains("compose")
}

/// Whether a YAML text may have the top-level key `services`. A quoted key or
/// a flow map counts, whatever it says.
fn may_have_services(text: &str) -> bool {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    text.lines()
        .any(|l| l.starts_with("services") || l.starts_with(['"', '\'', '{']))
}

/// Whether a workflow may already use the service `name` with Compose.
fn still_named(text: &str, name: &str) -> bool {
    text.contains("compose")
        && text.contains(name)
        && steps_of(text).map_or(true, |s| mentions(&s, name) > 0)
}

/// Remove from `names` each one that something other than the root Compose
/// file `main` may define, or that an unchanged workflow already uses. `None`
/// if that can't be told.
fn drop_elsewhere(
    main: &str,
    files: &[FileVersions],
    repo: Option<&dyn RepoFiles>,
    names: &mut HashSet<String>,
) -> Option<()> {
    let sets_compose = |path: &str, text: &str| path == ".env" && text.contains("COMPOSE_");
    for f in files {
        if sets_compose(f.path, f.merged) {
            return None;
        }
        // The new step itself names the service.
        if f.path != main && is_yaml_path(f.path) && !is_workflow(f.path) {
            drop_defined(f.merged, may_be_compose(f.path), names);
        }
    }
    let Some(repo) = repo.filter(|_| !names.is_empty()) else {
        return Some(());
    };
    // An unknown listing is not an empty one.
    let mut paths = repo.files_under("")?;
    // The repository may hold an older version of the merge's own files.
    paths.retain(|p| (p == ".env" || is_yaml_path(p)) && !files.iter().any(|f| f.path == p));
    if paths.iter().any(|p| NAMES.contains(&p.as_str())) {
        return None; // Compose may read that one instead
    }
    if paths.is_empty() {
        return Some(());
    }
    let texts = repo.read(&paths);
    if texts.len() != paths.len() {
        return None;
    }
    for (path, text) in paths.iter().zip(texts) {
        let text = text?;
        if sets_compose(path, &text) {
            return None;
        }
        if is_workflow(path) {
            names.retain(|name| !still_named(&text, name));
        } else if path != ".env" && (may_be_compose(path) || may_have_services(&text)) {
            drop_defined(&text, may_be_compose(path), names);
        }
    }
    Some(())
}

/// One `run:` of a workflow.
struct Script<'a> {
    job: &'a str,
    /// The value on the key's own line, then the lines below it.
    text: Vec<&'a str>,
    /// The shell lines, if they certainly run at the root of the repository
    /// and their failure fails the job.
    shell: Option<Vec<&'a str>>,
}

/// A command that certainly names a service.
#[derive(PartialEq)]
struct Use<'s> {
    program: &'static str,
    subcommand: String,
    service: String,
    job: &'s str,
}

/// Text in a job that may give it another Compose file or commit.
const REPLACES_FILES: [&str; 14] = [
    "compose.y",
    ".env",
    "git checkout",
    "git switch",
    "git clone",
    "git pull",
    "git reset",
    "git apply",
    "git merge",
    "git restore",
    "git -C",
    "gh pr checkout",
    "gh repo clone",
    "download-artifact",
];

/// Every `run:` of a workflow; `None` if it can't be read with certainty.
fn steps_of(text: &str) -> Option<Vec<Script<'_>>> {
    let mut scripts = Vec::new();
    if text.is_empty() {
        return Some(scripts);
    }
    if text.len() > MAX_FILE_BYTES {
        return None;
    }
    let lines = lines(text)?;
    let doc = entries(&lines)?;
    let plain = !text.contains("COMPOSE_") && !text.contains("workflow_call") && runs_at_root(&doc);
    let jobs = field(&doc, "jobs").filter(|e| e.inline().is_empty())?;
    for job in entries(jobs.body)? {
        if !job.inline().is_empty() {
            return None;
        }
        let fields = entries(job.body)?;
        let Some(steps) = field(&fields, "steps") else {
            continue; // calls a workflow
        };
        if !steps.inline().is_empty() {
            return None;
        }
        let items = block_items(steps.body)?;
        let steps: Option<Vec<_>> = items.iter().map(|item| entries(item)).collect();
        let steps = steps?;
        if steps.iter().flatten().any(|e| e.key.starts_with('{')) {
            return None; // a step in flow style
        }
        let replaced = |(_, l): &Line| REPLACES_FILES.iter().any(|r| l.contains(r));
        let windows = field(&fields, "runs-on").is_some_and(|e| e.inline().contains("windows"));
        let plain = plain
            && !windows
            && must_pass(&fields)
            && runs_at_root(&fields)
            && !job.body.iter().any(replaced)
            && !steps.iter().any(|s| checks_out_other(s));
        for step in &steps {
            let Some(run) = field(step, "run") else {
                continue;
            };
            let below = || run.body.iter().map(|&(_, text)| text);
            let shell = if !plain || !must_pass(step) || !is_plain_shell(step) {
                None
            } else if is_yaml_block_header(run.value) {
                run.value.starts_with('|').then(|| below().collect())
            } else {
                scalar(run.value)
                    .filter(|_| run.body.is_empty())
                    .map(|line| vec![line])
            };
            scripts.push(Script {
                job: job.key,
                text: std::iter::once(run.value).chain(below()).collect(),
                shell,
            });
        }
    }
    Some(scripts)
}

fn field<'e, 'l, 'a>(entries: &'e [Entry<'l, 'a>], key: &str) -> Option<&'e Entry<'l, 'a>> {
    entries.iter().find(|e| e.key == key)
}

/// Whether a job or step certainly runs in some build, and fails it.
fn must_pass(fields: &[Entry]) -> bool {
    let ignored = field(fields, "continue-on-error")
        .is_some_and(|e| e.inline() != "false" || !e.body.is_empty());
    let skipped = field(fields, "if").is_some_and(|e| {
        let text = e.inline().trim_matches(['"', '\'']);
        let text = text.strip_prefix("${{").unwrap_or(text).trim_start();
        !e.body.is_empty()
            || text.is_empty()
            || text.starts_with("false")
            || text.contains("failure()")
            || text.contains("cancelled()")
    });
    !ignored && !skipped
}

/// Whether a step, or a `defaults.run`, keeps the root as the directory and
/// a POSIX shell.
fn is_plain_shell(fields: &[Entry]) -> bool {
    let is_in = |key: &str, allowed: [&str; 2]| {
        field(fields, key).map_or(true, |e| {
            e.body.is_empty() && scalar(e.value).is_some_and(|v| allowed.contains(&v))
        })
    };
    is_in("working-directory", [".", "./"]) && is_in("shell", ["bash", "sh"])
}

/// [`is_plain_shell`] for the `defaults` of a workflow or job.
fn runs_at_root(fields: &[Entry]) -> bool {
    let Some(defaults) = field(fields, "defaults") else {
        return true;
    };
    let below = |e: &Entry| e.inline().is_empty();
    let read = || {
        let defaults = entries(Some(defaults).filter(|e| below(e))?.body)?;
        let Some(run) = field(&defaults, "run") else {
            return Some(true);
        };
        Some(is_plain_shell(&entries(
            Some(run).filter(|e| below(e))?.body,
        )?))
    };
    read().unwrap_or(false)
}

/// Whether a step checks out another repository, commit or directory.
fn checks_out_other(step: &[Entry]) -> bool {
    let checkout = field(step, "uses").is_some_and(|e| e.value.contains("checkout"));
    let Some(with) = field(step, "with").filter(|_| checkout) else {
        return false;
    };
    let plain = entries(with.body).filter(|_| with.inline().is_empty());
    plain.map_or(true, |inputs| {
        ["path", "repository", "ref"]
            .iter()
            .any(|key| field(&inputs, key).is_some())
    })
}

/// How often `name` is a word of a script that mentions `compose`, whatever
/// it means there.
fn mentions(scripts: &[Script], name: &str) -> usize {
    scripts
        .iter()
        .filter(|s| s.text.iter().any(|l| l.contains("compose")))
        .flat_map(|s| &s.text)
        .flat_map(|l| l.split(|c| !is_name_char(c)))
        .filter(|word| *word == name)
        .count()
}

fn certain_uses<'s>(scripts: &'s [Script]) -> Vec<Use<'s>> {
    let mut uses = Vec::new();
    for script in scripts {
        let shell = script.shell.as_deref().unwrap_or_default();
        if !shell.iter().any(|l| l.contains("compose")) {
            continue;
        }
        for command in commands(shell).unwrap_or_default() {
            let Some((program, subcommand, services)) = compose_command(&command) else {
                continue;
            };
            uses.extend(services.into_iter().map(|service| Use {
                program,
                subcommand: subcommand.to_string(),
                service: service.to_string(),
                job: script.job,
            }));
        }
    }
    uses
}

/// Words that may change the directory, skip commands or ignore a failure.
const GIVE_UP: [&str; 35] = [
    "cd", "pushd", "popd", "chdir", "if", "for", "while", "until", "case", "select", "function",
    "test", "[", "[[", "{", "!", "exit", "return", "trap", "eval", "source", ".", "alias", "then",
    "do", "else", "command", "which", "type", "hash", "grep", "pgrep", "diff", "cmp", "false",
];

/// The simple commands of a script, as far as their words are certain: a line
/// ends at the first quote, expansion or redirection. `None` if it isn't
/// certain that each command runs, at the root, and fails the script.
fn commands(lines: &[&str]) -> Option<Vec<String>> {
    let mut found = Vec::new();
    let mut lines = lines.iter();
    while let Some(first) = lines.next() {
        // The backslash stays, so that the line is cut there.
        let mut line = first.to_string();
        while line.ends_with('\\') {
            let Some(next) = lines.next() else { break };
            line.push(' ');
            line.push_str(next);
        }
        let count = |c: char| line.matches(c).count();
        if ["||", "<<", "$'"].iter().any(|s| line.contains(s))
            || line.trim_start().starts_with("${{") // any text at all
            || count('(') != count(')')
            || count('`') % 2 == 1
            || ends_in_quote(&line)
        {
            return None;
        }
        let mut words = line.split(|c: char| c.is_whitespace() || ";&|()".contains(c));
        if words.any(|w| GIVE_UP.contains(&w) || w.starts_with('+')) {
            return None;
        }
        if line.replace("&&", "").contains(['|', '&']) {
            continue;
        }
        let code = yaml_uncommented(&line);
        let code = match code.split_once(|c| "\"'`$(){}<>\\*?[]~!".contains(c)) {
            // A word that touches the cut goes on after it.
            Some((code, _)) => {
                code.trim_end_matches(|c: char| !c.is_whitespace() && !";&".contains(c))
            }
            None => code,
        };
        for command in code.split("&&").flat_map(|c| c.split(';')) {
            if command.split_whitespace().next() == Some("exec") {
                return None; // nothing after it runs
            }
            found.push(command.trim().to_string());
        }
    }
    Some(found)
}

/// Whether a shell quote that opens on `line` is still open at its end.
fn ends_in_quote(line: &str) -> bool {
    let mut open = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match open {
            _ if c == '\\' && open != Some('\'') => {
                chars.next();
            }
            Some(quote) if c == quote => open = None,
            None if matches!(c, '"' | '\'') => open = Some(c),
            _ => {}
        }
    }
    open.is_some()
}

/// The program, subcommand and services of a Compose command. `None` for any
/// other command, or if a word may be an option's value.
fn compose_command(command: &str) -> Option<(&'static str, &str, Vec<&str>)> {
    let mut words = command.split_whitespace();
    let program = match words.next()? {
        "docker-compose" => "docker-compose",
        "docker" if words.next()? == "compose" => "docker compose",
        _ => return None,
    };
    let subcommand = words.next()?;
    let (short, long) = flags(subcommand)?;
    let mut services = Vec::new();
    for word in words {
        if let Some(name) = word.strip_prefix("--") {
            let known = match name.split_once('=') {
                // These exit before or without looking for the service.
                Some((name, _)) => !matches!(name, "" | "help" | "dry-run" | "file"),
                None => long.contains(&name),
            };
            if !known {
                return None;
            }
        } else if let Some(letters) = word.strip_prefix('-') {
            if letters.is_empty() || !letters.chars().all(|c| short.contains(c)) {
                return None;
            }
        } else if !is_name(word) {
            return None;
        } else {
            services.push(word);
            if matches!(subcommand, "run" | "exec") {
                break; // the rest is the command to run
            }
        }
    }
    Some((program, subcommand, services))
}

/// The options of a subcommand that take no value: the letters of the short
/// ones, and the long ones. `None` for a subcommand that isn't read.
fn flags(subcommand: &str) -> Option<(&'static str, &'static [&'static str])> {
    Some(match subcommand {
        "up" => (
            "dVwy",
            &[
                "abort-on-container-exit",
                "abort-on-container-failure",
                "always-recreate-deps",
                "attach-dependencies",
                "build",
                "detach",
                "force-recreate",
                "menu",
                "no-build",
                "no-color",
                "no-deps",
                "no-log-prefix",
                "no-recreate",
                "no-start",
                "quiet-build",
                "quiet-pull",
                "remove-orphans",
                "renew-anon-volumes",
                "timestamps",
                "wait",
                "watch",
                "yes",
            ],
        ),
        "run" => (
            "diqtTP",
            &[
                "build",
                "detach",
                "interactive",
                "no-deps",
                "no-recreate",
                "no-tty",
                "no-TTY",
                "quiet",
                "quiet-build",
                "quiet-pull",
                "remove-orphans",
                "rm",
                "service-ports",
                "tty",
                "use-aliases",
            ],
        ),
        "exec" => (
            "ditT",
            &[
                "detach",
                "interactive",
                "no-tty",
                "no-TTY",
                "privileged",
                "tty",
            ],
        ),
        "build" => (
            "q",
            &[
                "check",
                "compress",
                "force-rm",
                "no-cache",
                "no-rm",
                "parallel",
                "pull",
                "push",
                "quiet",
                "with-dependencies",
            ],
        ),
        "logs" => ("t", &["follow", "no-color", "no-log-prefix", "timestamps"]),
        "restart" => ("", &["no-deps"]),
        _ => return None,
    })
}
