//! Key-level 3-way merge for YAML config files, on top of the shared keyed
//! merge core (`structured/keyed.rs`).
//! Its users are [`Format::GhaPins`](super::Format::GhaPins): GitHub Actions
//! workflows (`.github/workflows/*.y{a,}ml`) and `action.y{a,}ml`, through
//! [`merge_gha`], which composes it with the [`super::gha_pins`] rule; and
//! [`Format::YamlConfig`](super::Format::YamlConfig): Docker Compose files
//! ([`is_compose_name`]), through [`merge_config`], without the pin rule.
//!
//! The document must be a block mapping. Each key is an entry; a key whose
//! value is a nested block mapping (`jobs:`, a job, `env:`) merges key by
//! key, recursively, so two branches adding different jobs merge clean.
//! Every other value (scalars, block scalars, sequences such as `steps:`,
//! flow collections) is atomic and, when both sides changed it, merges as
//! lines (in a workflow, a clash of `uses:` pins bumped on both sides then
//! goes to the pin rule). Comments and blank lines belong to the key after them (comments
//! before the first key and after the last stay put), so they are kept, and
//! ours' formatting is kept byte for byte.
//!
//! Only plain block YAML is merged: tabs in indentation, anchors, aliases,
//! merge keys (`<<`), complex keys (`?`), directives, more than one
//! document, keep-chomping block scalars (`|+`), flow mappings at key level,
//! an unclosed quoted scalar (multi-line quoted strings), duplicate keys, or a missing final newline give
//! [`Structured::Unsupported`], and the line merge runs instead. The split
//! is a slice of the input and must print back byte for byte. The merged
//! text is parsed again; if it no longer parses the merge is a conflict.
//!
//! No clean result, git's line merge included, may repeat a key in a mapping
//! more often than base and both sides do (`added_twice`): both sides added
//! the key at places the line merge keeps apart, and most loaders would
//! silently drop one of the two values. That is a conflict. Plain `*.yaml`
//! files, which have no key merge, get the same check from
//! `structured/mod.rs`.
//!
//! Where neither the key merge nor git's line merge is clean, the
//! private `yaml_side_by_side` merge is asked: it also splits lists of named items
//! (`steps:`) and its result is used only when it is clean.

use super::keyed::{self, Body, Entry};
use super::{bump, gha_pins, yaml_side_by_side, Structured};
use crate::line;

/// Whether `name` (a file name) is a Docker Compose file:
/// `docker-compose.yml`, `compose.yaml`, or an override or variant of
/// either (`docker-compose.override.yml`, `compose.prod.yaml`).
pub fn is_compose_name(name: &str) -> bool {
    let Some(stem) = name
        .strip_suffix(".yml")
        .or_else(|| name.strip_suffix(".yaml"))
    else {
        return false;
    };
    ["compose", "docker-compose"].iter().any(|c| {
        stem.strip_prefix(c)
            .is_some_and(|r| r.is_empty() || (r.len() > 1 && r.starts_with('.')))
    })
}

/// Merge three versions of a GitHub Actions workflow or action file.
///
/// 1. The key-level merge ([`merge`], here with the pin step), in which an entry whose line merge
///    conflicts only on `uses:` pins bumped on both sides (`steps:` of a
///    job, a job's own `uses:`) is resolved by the pin rule
///    ([`gha_pins::merge_with`] on that entry's text, higher version wins),
///    so a pin bump and parallel job adds in one file merge clean; clean
///    wins.
/// 2. Otherwise the `uses:` pin rule ([`gha_pins::merge_with`]), which
///    resolves the same action bumped on both sides; clean wins.
/// 3. A key-level conflict is reported, on the clashing key
///    (`jobs.build`), only where git's line merge conflicts too. Anything
///    else (unreadable YAML, a clash git's line merge lines up) goes to the
///    line merge.
/// 4. The one conflict git wouldn't have: a clean result, from any step or
///    from the line merge, that repeats a key no version repeats as often
///    (both sides added it in different places) is a conflict on that key.
/// 5. Where all of that still leaves git's conflict, entries and named steps
///    side by side (the private `yaml_side_by_side` module); only a clean result counts.
pub fn merge_gha(
    base: &str,
    ours: &str,
    theirs: &str,
    diff_algorithm: line::DiffAlgorithm,
) -> Structured {
    merge_guarded(base, ours, theirs, diff_algorithm, true)
}

/// Merge three versions of a YAML config file that is not a workflow:
/// Docker Compose files ([`is_compose_name`]). The same as [`merge_gha`]
/// without its step 2: the `uses:` pin rule is GitHub Actions' own and
/// never runs here, so a `uses:` value changed on both sides stays a
/// conflict. A key both sides added is never left twice, as in
/// [`merge_gha`]. For supported inputs even a clean line merge must preserve
/// the edits at each path. Ambiguous overlapping removals conflict.
pub fn merge_config(
    base: &str,
    ours: &str,
    theirs: &str,
    diff_algorithm: line::DiffAlgorithm,
) -> Structured {
    merge_guarded(base, ours, theirs, diff_algorithm, false)
}

/// [`merge_deferring`], with a clean result (its own, or the line merge it
/// defers to) that repeats a key turned into a conflict ([`added_twice`]).
/// Where the line merge conflicts too, a clean [`yaml_side_by_side::merge`]
/// wins; where it is clean, that merge is never asked.
fn merge_guarded(
    base: &str,
    ours: &str,
    theirs: &str,
    diff_algorithm: line::DiffAlgorithm,
    pins: bool,
) -> Structured {
    let sides = [base, ours, theirs];
    let before = recorded_bumps();
    let result = merge_deferring(base, ours, theirs, diff_algorithm, pins);
    let twice = if let Structured::Clean(text) = &result {
        added_twice(sides, text)
    } else {
        let opts = line::MergeOptions {
            diff_algorithm,
            ..line::MergeOptions::default()
        };
        let labels = line::Labels::default();
        let lm = line::merge_lines_with_options(base, ours, theirs, &labels, &opts);
        if !lm.is_clean() {
            let beside = yaml_side_by_side::merge(base, ours, theirs);
            if matches!(beside, Structured::Clean(_)) {
                // It resolves no pin: forget those a failed attempt recorded.
                forget_bumps(before);
                return beside;
            }
        }
        (lm.is_clean() && matches!(result, Structured::Unsupported))
            .then(|| added_twice(sides, &lm.text))
            .flatten()
    };
    twice.map_or(result, |key| Structured::conflict_on(&key))
}

/// How many resolved bumps the caller's scope holds.
fn recorded_bumps() -> usize {
    bump::SCOPE.with(|s| s.borrow().resolved.as_ref().map_or(0, Vec::len))
}

/// Drop the bumps recorded after the first `keep`.
fn forget_bumps(keep: usize) {
    bump::SCOPE.with(|s| {
        if let Some(v) = s.borrow_mut().resolved.as_mut() {
            v.truncate(keep);
        }
    });
}

/// The key (dotted path) that `merged`, a clean merge of `sides` (base, ours
/// and theirs), repeats within a mapping more often than any of them does:
/// both sides added it, in different places. The smallest path when there
/// are several; `None` when there is none, or a version can't be read.
pub(super) fn added_twice(sides: [&str; 3], merged: &str) -> Option<String> {
    let merged = repeats(merged)?;
    if merged.is_empty() {
        return None;
    }
    let [b, o, t] = sides.map(repeats);
    let sides = [b?, o?, t?];
    merged
        .into_iter()
        .filter(|(path, n)| !sides.iter().any(|s| s.get(path).is_some_and(|m| m >= n)))
        .map(|(path, _)| path)
        .min()
        .map(|path| path.replace('\0', "."))
}

/// A block mapping open at some line, for [`repeats`].
struct Frame {
    indent: usize,
    /// The path of the key it is the value of, each key ended by a NUL.
    path: String,
    last_key: String,
    keys: std::collections::HashSet<String>,
}

/// The keys `text` repeats within one block mapping, by path (NUL-separated;
/// list items and documents don't count in it), each with the number of
/// surplus copies over all mappings at that path. `None` when the text can't
/// be read: outside [`lines_ok`], templated (the branches of an `if` may
/// repeat a key), or a flow collection that never closes. Unlike [`parse`]
/// this accepts repeated keys and more than one document.
fn repeats(text: &str) -> Option<std::collections::HashMap<String, usize>> {
    if !lines_ok(text) {
        return None;
    }
    let mut surplus = std::collections::HashMap::new();
    let mut stack: Vec<Frame> = Vec::new();
    // Lines indented deeper than this are the text of a block scalar.
    let mut block: Option<usize> = None;
    // Open brackets of a flow collection that spans lines.
    let mut flow = 0;
    for (_, l) in keyed::lines(text) {
        if let Some(limit) = block {
            if l.trim().is_empty() || indent(l) > limit {
                continue;
            }
            block = None;
        }
        if flow > 0 {
            flow = flow_depth(l, flow)?;
            continue;
        }
        if is_trivia(l) {
            continue;
        }
        if let Some(rest) = l.strip_prefix("---") {
            if rest.is_empty() || rest.starts_with(' ') {
                if !is_trivia(rest) {
                    return None;
                }
                stack.clear();
                continue;
            }
        }
        let mut s = l.trim();
        let end = l.trim_end().len();
        // Each list item is a value of its own: close the mappings inside
        // the item before it.
        let mut dash = None;
        while s == "-" || s.starts_with("- ") {
            let col = end - s.len();
            if dash.is_none() {
                close(&mut stack, col);
            }
            dash = Some(col);
            s = s[1..].trim_start();
        }
        if s.is_empty() || s.starts_with('#') {
            continue;
        }
        if ["{{", "{%", "<%"].iter().any(|t| s.starts_with(t)) {
            return None;
        }
        let col = end - s.len();
        close(&mut stack, col);
        let key = key_of(s).map(|(key, _)| key);
        let is_key = key.is_some();
        if let Some(key) = key {
            if !stack.last().is_some_and(|f| f.indent == col) {
                let path = stack
                    .last()
                    .map_or_else(String::new, |f| format!("{}{}\0", f.path, f.last_key));
                stack.push(Frame {
                    indent: col,
                    path,
                    last_key: String::new(),
                    keys: std::collections::HashSet::new(),
                });
            }
            let f = stack.last_mut()?;
            if !f.keys.insert(key.clone()) {
                *surplus.entry(format!("{}{key}", f.path)).or_insert(0) += 1;
            }
            f.last_key = key;
        }
        let value = s.split_once(": ").map(|(_, v)| v.trim_start());
        let v = checked_scalar(s, value)?;
        if v.starts_with(['[', '{']) {
            flow = flow_depth(v, 0)?;
        } else if v.starts_with(['|', '>']) {
            // The text of `- |` may start in the column of the `|`.
            block = Some(if is_key { col } else { dash? });
        }
    }
    (flow == 0).then_some(surplus)
}

/// Drop the mappings indented deeper than `col`: a line there ends them.
fn close(stack: &mut Vec<Frame>, col: usize) {
    while stack.last().is_some_and(|f| f.indent > col) {
        stack.pop();
    }
}

/// The brackets still open after `l`, a line of a flow collection that
/// starts with `depth` open. `None` when a quote does not close on the line.
fn flow_depth(l: &str, mut depth: usize) -> Option<usize> {
    let mut bytes = l.bytes();
    let mut prev = b' ';
    while let Some(c) = bytes.next() {
        match c {
            b'"' | b'\'' => loop {
                match bytes.next()? {
                    b'\\' if c == b'"' => {
                        bytes.next()?;
                    }
                    q if q == c => break,
                    _ => {}
                }
            },
            b'#' if prev.is_ascii_whitespace() => break,
            b'[' | b'{' => depth += 1,
            b']' | b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
        prev = c;
    }
    Some(depth)
}

/// [`merge`], then (with `pins`) the `uses:` pin rule, then the guard that
/// checks whether deferring to the line merge is safe.
fn merge_deferring(
    base: &str,
    ours: &str,
    theirs: &str,
    diff_algorithm: line::DiffAlgorithm,
    pins: bool,
) -> Structured {
    // Pins resolved inside a key-level merge that does not come out clean
    // were never applied: forget them, so the pin rule below doesn't report
    // them twice.
    let before = recorded_bumps();
    let keyed = merge_keyed(base, ours, theirs, pins.then_some(diff_algorithm));
    if matches!(keyed, Structured::Clean(_)) {
        return keyed;
    }
    forget_bumps(before);
    if pins {
        let pins = gha_pins::merge_with(base, ours, theirs, diff_algorithm);
        if matches!(pins, Structured::Clean(_)) || !keyed.is_conflict() {
            return pins;
        }
    } else if !keyed.is_conflict() {
        return Structured::Unsupported;
    }
    let opts = line::MergeOptions {
        diff_algorithm,
        ..line::MergeOptions::default()
    };
    let lm = line::merge_lines_with_options(base, ours, theirs, &line::Labels::default(), &opts);
    if lm.is_clean() && (pins || compose_fallback_ok(base, ours, theirs, &lm.text)) {
        Structured::Unsupported
    } else {
        keyed
    }
}

// A line diff represents a move as a deletion and an insertion. If the
// other side deletes the same line, the insertion can resurrect it even
// in a syntactically valid merge. Check multiplicity within each YAML path
// so identical lines in unrelated services cannot mask the loss.
pub(super) fn preserves_lines(docs: [&Body<'_>; 4]) -> bool {
    type Leaves<'a> = std::collections::HashMap<String, [Option<&'a str>; 4]>;
    fn collect<'a>(body: &Body<'a>, path: &str, column: usize, leaves: &mut Leaves<'a>) {
        for entry in &body.members {
            let key = format!("{path}\0{}", entry.key);
            if let Some(inner) = &entry.body {
                collect(inner, &key, column, leaves);
            } else {
                leaves.entry(key).or_default()[column] = Some(entry.text);
            }
        }
    }
    let mut leaves = Leaves::new();
    for (column, doc) in docs.into_iter().enumerate() {
        collect(doc, "", column, &mut leaves);
    }
    leaves.iter().all(|(path, &[b, o, t, m])| {
        if o == b {
            return m == t;
        }
        if t == b || o == t {
            return m == o;
        }
        let [Some(b), Some(o), Some(t), Some(m)] = [b, o, t, m] else {
            return false;
        };
        // Environment list items are keyed by variable name. Insertions
        // at opposite ends can give one variable two different values.
        if path.ends_with("\0environment") {
            let mut names = std::collections::HashSet::new();
            for item in m.lines().filter_map(|l| l.trim().strip_prefix("- ")) {
                let name = item.trim_matches(['\'', '"']).split('=').next().unwrap();
                if !names.insert(name) {
                    return false;
                }
            }
        }
        let mut counts = std::collections::HashMap::<_, [usize; 4]>::new();
        for (column, text) in [b, o, t, m].into_iter().enumerate() {
            for line in text.lines().filter(|l| !is_trivia(l)) {
                counts.entry(line).or_default()[column] += 1;
            }
        }
        // When both different edits remove the same item, one may be
        // replacing it elsewhere. A line diff cannot prove they agree.
        counts.values().all(|&[b, o, t, m]| {
            if o == b {
                m == t
            } else if t == b {
                m == o
            } else {
                o == t && o > b && m == o
            }
        })
    })
}

pub(super) fn compose_fallback_ok(b: &str, o: &str, t: &str, m: &str) -> bool {
    let [Some(b), Some(o), Some(t), Some(m)] = [b, o, t, m].map(parse) else {
        return false;
    };
    preserves_lines([&b, &o, &t, &m])
}

/// Merge three versions of a YAML file. See the module docs.
pub fn merge(base: &str, ours: &str, theirs: &str) -> Structured {
    merge_keyed(base, ours, theirs, None)
}

/// [`merge`]; with `pins` (the diff algorithm), an entry whose line merge
/// conflicts goes to the `uses:` pin rule ([`gha_pins::merge_with`]) on
/// that entry's text before it is called a conflict.
fn merge_keyed(
    base: &str,
    ours: &str,
    theirs: &str,
    pins: Option<line::DiffAlgorithm>,
) -> Structured {
    let (Some(b), Some(o), Some(t)) = (parse(base), parse(ours), parse(theirs)) else {
        return Structured::Unsupported;
    };
    // Members are joined from different sides: a map indented differently
    // on two sides would turn one side's keys into the other's values.
    let mut seen = std::collections::HashMap::new();
    if ![&b, &o, &t].iter().all(|d| same_indents(d, "", &mut seen)) {
        return Structured::Unsupported;
    }
    let resolve = |b: &str, o: &str, t: &str| match gha_pins::merge_with(b, o, t, pins?) {
        Structured::Clean(text) => Some(text),
        _ => None,
    };
    let (text, keys) = match keyed::merge_body_with(Some(&b), &o, &t, &fragment_ok, &resolve) {
        Ok(m) => m,
        Err(keyed::Conflict) => {
            let mut path = Vec::new();
            clash(Some(&b), &o, &t, &mut path);
            return match path.is_empty() {
                true => Structured::conflict_on("(root)"),
                false => Structured::conflict_on(&path.join(".")),
            };
        }
    };
    match parse(&text) {
        Some(m)
            if m.members.iter().map(|e| e.key.as_str()).eq(keys)
                && (pins.is_some() || preserves_lines([&b, &o, &t, &m])) =>
        {
            Structured::Clean(text)
        }
        _ => Structured::unnamed_conflict(),
    }
}

/// The first key both sides changed differently, pushed onto `path` (the
/// keys from the document down). Leaves `path` as it was when the clash is
/// in this map's own head or tail.
fn clash<'e, 'a>(
    b: Option<&'e Body<'a>>,
    o: &'e Body<'a>,
    t: &'e Body<'a>,
    path: &mut Vec<&'e str>,
) {
    let find = |m: Option<&'e Body<'a>>, k: &str| -> Option<&'e Entry<'a>> {
        m?.members.iter().find(|e| e.key == k)
    };
    let t_only = t.members.iter().filter(|e| find(Some(o), &e.key).is_none());
    for k in o.members.iter().chain(t_only).map(|e| e.key.as_str()) {
        let (be, oe, te) = (find(b, k), find(Some(o), k), find(Some(t), k));
        let text = |e: Option<&Entry<'a>>| e.map(|e| e.text);
        let (bt, ot, tt) = (text(be), text(oe), text(te));
        if ot == tt || tt == bt || ot == bt {
            continue;
        }
        path.push(k);
        let bodies = (
            be.map(|e| e.body.as_ref()),
            oe.and_then(|e| e.body.as_ref()),
            te.and_then(|e| e.body.as_ref()),
        );
        match bodies {
            (None, Some(ob), Some(tb)) => clash(None, ob, tb, path),
            (Some(Some(bb)), Some(ob), Some(tb)) => clash(Some(bb), ob, tb, path),
            _ => {}
        }
        return;
    }
}

/// Record the member indent of every nested map under `body` (keyed by its
/// key path, NUL-separated) in `seen`; `false` if a map already seen (in
/// another version) has its members at a different indent.
fn same_indents(
    body: &Body<'_>,
    path: &str,
    seen: &mut std::collections::HashMap<String, usize>,
) -> bool {
    for e in &body.members {
        let Some(inner) = &e.body else { continue };
        let Some(first) = inner.members.first() else {
            continue;
        };
        let Some(n) = keyed::lines(first.text)
            .iter()
            .find(|l| !is_trivia(l.1))
            .map(|l| indent(l.1))
        else {
            return false;
        };
        let p = format!("{path}\0{}", e.key);
        if *seen.entry(p.clone()).or_insert(n) != n || !same_indents(inner, &p, seen) {
            return false;
        }
    }
    true
}

/// `text` (a line merge of entry `ours`) is still one entry with its key,
/// at its indent.
fn fragment_ok(text: &str, ours: &Entry<'_>) -> bool {
    let Some(n) = keyed::lines(ours.text)
        .iter()
        .find(|l| !is_trivia(l.1))
        .map(|l| indent(l.1))
    else {
        return false;
    };
    if !text.ends_with('\n') || !lines_ok(text) {
        return false;
    }
    let ls = keyed::lines(text);
    map(text, &ls, 0, ls.len(), n, false, Mode::default()).is_some_and(|m| {
        m.members.len() == 1
            && m.members[0].key == ours.key
            && m.members[0].body.is_some() == ours.body.is_some()
    })
}

pub(super) fn indent(l: &str) -> usize {
    l.len() - l.trim_start_matches(' ').len()
}

pub(super) fn is_trivia(l: &str) -> bool {
    let s = l.trim();
    s.is_empty() || s.starts_with('#')
}

/// A block sequence item at the start of `l` (after its indent).
pub(super) fn is_dash(l: &str) -> bool {
    let s = &l[indent(l)..];
    s == "-" || s.starts_with("- ")
}

/// Split a YAML document into entries; `None` outside the supported subset.
fn parse(text: &str) -> Option<Body<'_>> {
    parse_mode(text, false)
}

/// [`parse`], for [`yaml_side_by_side`]: the text of block scalars is not
/// checked (a shell `*)` is no alias), tags and templates are refused, and
/// an entry whose value is a list of mappings has a [`Body`] with one member
/// per item (see [`items`]).
pub(super) fn parse_lists(text: &str) -> Option<Body<'_>> {
    fn exact(e: &Entry<'_>) -> bool {
        match &e.body {
            Some(b) => b.render() == e.text && b.members.iter().all(exact),
            None => true,
        }
    }
    parse_mode(text, true).filter(|d| d.members.iter().all(exact))
}

/// `text` (a merged entry) read as [`parse_lists`] reads it, when it is one
/// entry: a key, or the first key of a list item with its dash.
pub(super) fn parse_lists_entry(text: &str) -> Option<Entry<'_>> {
    if !text.ends_with('\n') || !lines_check(text, true) {
        return None;
    }
    let ls = keyed::lines(text);
    let k = ls.iter().position(|l| !is_trivia(l.1))?;
    let dash = is_dash(ls[k].1).then_some(k);
    let n = dash.map_or(indent(ls[k].1), |_| item_column(ls[k].1));
    let mode = Mode { lists: true, dash };
    let mut m = map(text, &ls, 0, ls.len(), n, false, mode)?;
    (m.members.len() == 1).then(|| m.members.remove(0))
}

/// How [`map`] reads its lines.
#[derive(Debug, Clone, Copy, Default)]
struct Mode {
    /// Split lists of mappings into items.
    lists: bool,
    /// The line that holds the dash of the list item the map is: its first
    /// key starts after the dash.
    dash: Option<usize>,
}

fn parse_mode(text: &str, lists: bool) -> Option<Body<'_>> {
    if !(text.is_empty() || text.ends_with('\n')) || !lines_check(text, lists) {
        return None;
    }
    let ls = keyed::lines(text);
    let first = ls.iter().position(|l| !is_trivia(l.1));
    // A leading `---` belongs to the head; any other is a second document.
    let mut start = 0;
    for (i, l) in ls.iter().enumerate() {
        let s = l.1.trim_end();
        if s == "---" || s.starts_with("--- ") {
            if Some(i) != first || s != "---" {
                return None;
            }
            start = i + 1;
        }
    }
    let at = |i: usize| ls.get(i).map_or(text.len(), |l| l.0);
    let mode = Mode { lists, dash: None };
    let mut doc = map(text, &ls, start, ls.len(), 0, true, mode)?;
    doc.head = &text[..at(start) + doc.head.len()];
    (doc.render() == text).then_some(doc)
}

/// Line checks for constructs a key-wise merge can't handle safely.
fn lines_ok(text: &str) -> bool {
    lines_check(text, false)
}

/// [`lines_ok`]; with `lists` as [`parse_lists`] wants it: the text of block
/// scalars is skipped, and tags and template lines outside it are refused.
fn lines_check(text: &str, lists: bool) -> bool {
    let mut block = None;
    for (_, l) in keyed::lines(text) {
        if lists && block.is_some_and(|col| l.trim().is_empty() || indent(l) > col) {
            continue;
        }
        if l.trim_start_matches(' ').starts_with('\t') {
            return false;
        }
        let mut s = l.trim();
        if s == "..." || (indent(l) == 0 && s.starts_with('%')) {
            return false;
        }
        while let Some(r) = s.strip_prefix("- ") {
            s = r.trim_start();
        }
        let node = |v: &str| {
            let sigil = |c: char| {
                v.strip_prefix(c)
                    .is_some_and(|r| r.starts_with(|x: char| !x.is_whitespace()))
            };
            let header = v.split(" #").next().unwrap_or(v);
            // An anchor or alias inside a flow collection (`[*p]`,
            // `{a: &p 1}`): rejected wherever it could be, since a merge
            // could keep the alias and drop its anchor.
            let flow_ref = (v.starts_with('[') || v.starts_with('{')) && unsafe_flow(v, false);
            !(flow_ref
                || sigil('&')
                || sigil('*')
                || ((v.starts_with('|') || v.starts_with('>')) && header.contains('+')))
        };
        if s == "?" || s.starts_with("? ") || s.starts_with("<<") || !node(s) {
            return false;
        }
        let value = s.split_once(": ").map(|(_, v)| v.trim_start());
        if value.is_some_and(|v| !node(v)) {
            return false;
        }

        // Keep the checks above even in scripts, but allow arbitrary quotes
        // in block content. A sibling of "- run: |" ends the block.
        if block.is_some_and(|col| s.is_empty() || indent(l) > col) {
            continue;
        }
        block = None;
        if is_trivia(l) {
            continue;
        }
        let col = l.trim_end().len() - s.len();
        let Some(v) = checked_scalar(s, value) else {
            return false;
        };
        if lists
            && (s.starts_with('!')
                || v.starts_with(['!', '&', '*'])
                || value.is_some_and(|v| v.starts_with('!'))
                || ["{{", "{%", "<%"].iter().any(|t| s.starts_with(t)))
        {
            return false;
        }
        if v.starts_with(['|', '>']) {
            block = Some(col);
        }
    }
    true
}

/// Return the value after checking that quotes close on this line. Only
/// plain keys can use the first ": " as their separator.
fn checked_scalar<'a>(mut v: &'a str, mut plain_value: Option<&'a str>) -> Option<&'a str> {
    loop {
        if v.starts_with('!') {
            v = v
                .split_once(char::is_whitespace)
                .map_or("", |(_, r)| r.trim_start());
        }
        match v.as_bytes().first() {
            Some(b'[' | b'{') => return (!unsafe_flow(v, true)).then_some(v),
            Some(q @ (b'"' | b'\'')) => {
                let mut bytes = v.bytes().enumerate().skip(1).peekable();
                let rest = loop {
                    let (i, c) = bytes.next()?;
                    if (*q == b'"' && c == b'\\')
                        || (*q == b'\'' && c == *q && bytes.peek().is_some_and(|(_, c)| c == q))
                    {
                        bytes.next()?;
                    } else if c == *q {
                        break v[i + 1..].trim_start();
                    }
                };
                if rest.is_empty() || rest.starts_with('#') || rest == ":" {
                    return Some(v);
                }
                v = rest.strip_prefix(": ")?.trim_start();
            }
            _ => match plain_value {
                Some(value) => v = value,
                None => return Some(v),
            },
        }
        plain_value = None;
    }
}

/// Reject references outside quotes, and optionally unclosed quotes.
fn unsafe_flow(v: &str, check_quotes: bool) -> bool {
    let b = v.as_bytes();
    let mut quote = None;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match quote {
            Some(b'"') if c == b'\\' => i += 1,
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == b'"' || c == b'\'' => quote = Some(c),
            None if c == b'#' && i > 0 && b[i - 1] == b' ' => return false,
            None if (c == b'&' || c == b'*')
                && b.get(i + 1).is_some_and(|n| !n.is_ascii_whitespace()) =>
            {
                return true
            }
            None => {}
        }
        i += 1;
    }
    check_quotes && quote.is_some()
}

/// The block mapping at indent `n` in lines `lo..hi`. At the document level
/// (`doc`) comments before the first key are the head; in a nested map they
/// belong to the first key, and the head is empty.
fn map<'a>(
    text: &'a str,
    ls: &[(usize, &'a str)],
    lo: usize,
    hi: usize,
    n: usize,
    doc: bool,
    mode: Mode,
) -> Option<Body<'a>> {
    let at = |i: usize| ls.get(i).map_or(text.len(), |l| l.0);
    let mut keys = Vec::new();
    for (i, l) in ls.iter().enumerate().take(hi).skip(lo) {
        if is_trivia(l.1) {
            continue;
        }
        if mode.dash == Some(i) {
            if item_column(l.1) != n || !keys.is_empty() {
                return None;
            }
            keys.push(i);
            continue;
        }
        let ind = indent(l.1);
        if ind < n {
            return None;
        }
        if ind == n && !is_dash(l.1) {
            keys.push(i);
        } else if keys.is_empty() {
            return None; // content before the first key
        }
    }
    let Some(&first) = keys.first() else {
        return doc.then(|| Body {
            head: &text[at(lo)..at(hi)],
            members: Vec::new(),
            tail: "",
        });
    };
    // Each key runs to the next, less trailing blank lines and comments no
    // deeper than the key (those go with the next key).
    let ends = ends(ls, &keys, hi, n);
    let head_end = if doc { first } else { lo };
    let mut members = Vec::with_capacity(keys.len());
    for (j, &k) in keys.iter().enumerate() {
        let from = if j == 0 { head_end } else { ends[j - 1] };
        members.push(entry(text, ls, from, k, ends[j], n, mode.lists)?);
    }
    let last = ends[ends.len() - 1];
    let body = Body {
        head: &text[at(lo)..at(head_end)],
        members,
        tail: &text[at(last)..at(hi)],
    };
    (!body.has_duplicate_keys()).then_some(body)
}

/// Where each entry that starts at `starts` (column `n`) ends, before `hi`:
/// at the next one, less trailing blank lines and comments no deeper than
/// `n`.
fn ends(ls: &[(usize, &str)], starts: &[usize], hi: usize, n: usize) -> Vec<usize> {
    let mut ends = Vec::with_capacity(starts.len());
    for (j, &k) in starts.iter().enumerate() {
        let mut e = starts.get(j + 1).copied().unwrap_or(hi);
        while e > k + 1 {
            let l = ls[e - 1].1;
            if l.trim().is_empty() || (l.trim_start().starts_with('#') && indent(l) <= n) {
                e -= 1;
            } else {
                break;
            }
        }
        ends.push(e);
    }
    ends
}

/// The column of the text after the dash of a list item's first line.
fn item_column(l: &str) -> usize {
    let n = indent(l) + 1;
    n + l.get(n..).map_or(0, indent)
}

/// The list whose dashes are at column `n` in lines `lo..hi`, one member per
/// item: keyed `- name:` and the item's name, or `- ` and its first line
/// when it has none. `None`, and the list is one value, when an item is not
/// a block mapping, a name is not a scalar on one line, or two items have
/// the same key.
fn items<'a>(
    text: &'a str,
    ls: &[(usize, &'a str)],
    lo: usize,
    hi: usize,
    n: usize,
) -> Option<Body<'a>> {
    let at = |i: usize| ls.get(i).map_or(text.len(), |l| l.0);
    let mut dashes = Vec::new();
    for (i, l) in ls.iter().enumerate().take(hi).skip(lo) {
        if is_trivia(l.1) || indent(l.1) > n {
            continue;
        }
        if indent(l.1) < n || !is_dash(l.1) {
            return None;
        }
        dashes.push(i);
    }
    let ends = ends(ls, &dashes, hi, n);
    let mut members = Vec::with_capacity(dashes.len());
    let mut from = lo;
    for (&k, &end) in dashes.iter().zip(&ends) {
        let mode = Mode {
            lists: true,
            dash: Some(k),
        };
        let first = ls[k].1;
        let body = map(text, ls, from, end, item_column(first), false, mode)?;
        let key = match body.members.iter().find(|e| e.key == "name") {
            Some(e) => format!("- name:{}", plain_value(e)?),
            None => format!("- {}", first.trim()[1..].trim_start()),
        };
        members.push(Entry {
            key,
            text: &text[at(from)..at(end)],
            body: Some(body),
        });
        from = end;
    }
    let body = Body {
        head: "",
        members,
        tail: &text[at(from)..at(hi)],
    };
    (!body.has_duplicate_keys()).then_some(body)
}

/// The scalar value of an entry read by [`parse_lists`], without quotes and
/// comment. `None` unless it is a plain or quoted scalar on the key's line
/// with nothing to unescape.
pub(super) fn plain_value<'a>(e: &Entry<'a>) -> Option<&'a str> {
    let mut lines = e.text.lines().filter(|l| !is_trivia(l));
    let l = lines.next()?;
    if lines.next().is_some() {
        return None;
    }
    let col = if is_dash(l) {
        item_column(l)
    } else {
        indent(l)
    };
    let v = key_of(l.get(col..)?)?.1.trim();
    let v = match v.as_bytes().first()? {
        q @ (b'"' | b'\'') => {
            let (inner, rest) = v[1..].split_once(*q as char)?;
            let rest = rest.trim_start();
            if inner.contains('\\') || !(rest.is_empty() || rest.starts_with('#')) {
                return None;
            }
            inner
        }
        b'|' | b'>' | b'[' | b'{' | b'#' => return None,
        _ => v.split(" #").next()?.trim_end(),
    };
    (!v.is_empty()).then_some(v)
}

/// The entry whose key is on line `k` (indent `n`), spanning lines
/// `from..end`.
fn entry<'a>(
    text: &'a str,
    ls: &[(usize, &'a str)],
    from: usize,
    k: usize,
    end: usize,
    n: usize,
    lists: bool,
) -> Option<Entry<'a>> {
    let at = |i: usize| ls.get(i).map_or(text.len(), |l| l.0);
    let (key, value) = key_of(ls[k].1.get(n..)?)?;
    let value = value.trim();
    let mut body = None;
    if value.is_empty() || value.starts_with('#') {
        let next = (k + 1..end).find(|&i| !is_trivia(ls[i].1));
        if let Some(f) = next {
            let m = indent(ls[f].1);
            if m > n && !is_dash(ls[f].1) {
                let mode = Mode { lists, dash: None };
                let inner = map(text, ls, k + 1, end, m, false, mode)?;
                body = Some(Body {
                    head: &text[at(from)..at(k + 1)],
                    members: inner.members,
                    tail: inner.tail,
                });
            } else if lists && is_dash(ls[f].1) {
                body = items(text, ls, k + 1, end, m).map(|inner| Body {
                    head: &text[at(from)..at(k + 1)],
                    ..inner
                });
            }
        }
    }
    Some(Entry {
        key,
        text: &text[at(from)..at(end)],
        body,
    })
}

/// The key of a `key: value` line (quotes removed) and what follows the
/// colon.
pub(super) fn key_of(s: &str) -> Option<(String, &str)> {
    let (key, rest) = match s.as_bytes().first()? {
        q @ (b'"' | b'\'') => {
            let q = *q as char;
            let end = s[1..].find(q)?;
            let k = &s[1..1 + end];
            let rest = &s[2 + end..];
            if k.contains('\\') || rest.starts_with(q) {
                return None;
            }
            (k, rest)
        }
        _ => {
            let b = s.as_bytes();
            let p = (0..b.len())
                .find(|&i| b[i] == b':' && matches!(b.get(i + 1), None | Some(b' ')))?;
            let k = &s[..p];
            if k.is_empty()
                || k.ends_with(' ')
                || k.contains(" #")
                || k.starts_with(|c: char| "-?:,[]{}#&*!|>'\"%@`".contains(c))
            {
                return None;
            }
            (k, &s[p..])
        }
    };
    let rest = rest.strip_prefix(':')?;
    if !(rest.is_empty() || rest.starts_with(' ')) {
        return None;
    }
    Some((key.to_owned(), rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean(base: &str, ours: &str, theirs: &str) -> String {
        match merge(base, ours, theirs) {
            Structured::Clean(s) => s,
            other => panic!("expected clean, got {other:?}"),
        }
    }

    #[test]
    fn round_trips_and_splits() {
        let doc = "---\n# ci\nname: CI\n\"on\": [push]\n\njobs:\n  # the build\n  build:\n    runs-on: ubuntu-latest\n    steps:\n    - uses: a\n    - run: |\n        echo hi\n        # not a comment\n\n  test:\n    env:\n      A: 1\n# end\n";
        let d = parse(doc).unwrap();
        assert_eq!(d.render(), doc);
        assert_eq!(d.head, "---\n# ci\n");
        assert_eq!(d.tail, "# end\n");
        let keys: Vec<_> = d.members.iter().map(|e| e.key.as_str()).collect();
        assert_eq!(keys, ["name", "on", "jobs"]);
        let jobs = d.members[2].body.as_ref().unwrap();
        assert_eq!(jobs.head, "\njobs:\n");
        assert_eq!(jobs.members[0].key, "build");
        assert!(jobs.members[0].text.starts_with("  # the build\n"));
        assert!(jobs.members[0].text.ends_with("# not a comment\n"));
        assert!(jobs.members[1].text.starts_with("\n  test:\n"));
        let build = jobs.members[0].body.as_ref().unwrap();
        assert!(build.members[1].body.is_none(), "steps is a sequence");
    }

    #[test]
    fn unsupported_inputs() {
        for bad in [
            "a: 1",                   // no final newline
            "a: 1\na: 2\n",           // duplicate key
            "a: &x 1\nb: *x\n",       // anchors and aliases
            "a:\n  <<: *x\n",         // merge key
            "? a\n: 1\n",             // complex key
            "a: 1\n---\nb: 2\n",      // two documents
            "%YAML 1.2\n---\na: 1\n", // directive
            "a: |+\n  x\n\n",         // keep chomping
            "a:\n\tb: 1\n",           // tab indent
            "- a\n- b\n",             // not a mapping
            "{a: 1}\n",               // flow mapping
            "a: 1\n  b: 2\nc\n",      // not a key
            "a:\n    b: 1\n  c: 2\n", // ragged nested map
            "a: 1\n...\n",            // document end
            "a: \"x\nb: 1\"\n",
            "a: 'x\nb: 1'\n",
            "j:\n  a: \"x\n  b: 1\"\n",
            "a:\n- \"x\nb: 1\"\n",
            "a: !!str \"x\nb: 1\"\n",
            "a: [\"x\nb: 1\"]\n",
            "\"k\": \"x\nb: 1\"\n",
            "\"a: b\": \"c\n",
            "a: \"x\\\"\nb: 1\"\n",
            "a: 'it''s\nb: 1'\n",
            "a: \"x\" junk\n",
            "a:\n- run: |\n    echo\n  name: \"x\nb: 1\"\n",
        ] {
            assert!(parse(bad).is_none(), "{bad}");
            assert_eq!(
                merge("a: 1\n", bad, "a: 1\n"),
                Structured::Unsupported,
                "{bad}"
            );
        }
        assert!(parse("").is_some());
        assert!(parse("# only a comment\n").is_some());
        assert!(parse("run: a && b\nx: \"*.txt\"\n").is_some());
    }

    /// [`parse_lists`] skips the text of block scalars and splits lists;
    /// [`parse`] does neither, as before.
    #[test]
    fn only_parse_lists_reads_scripts_and_lists() {
        for script in ["*) echo ;;", "<<EOF", "? x", "\tx", "&bg x", "..."] {
            let doc = format!("steps:\n  - run: |\n      a\n      {script}\n    k: 1\n");
            assert!(parse(&doc).is_none(), "{doc}");
            assert!(parse_lists(&doc).is_some(), "{doc}");
        }
        let doc = "l:\n  # one\n  - k: 1\n    name: \"a b\" # c\n\n  - uses: x\n    list:\n    - p: 1\n    - q\n# end\n";
        assert!(parse(doc).unwrap().members[0].body.is_none());
        let d = parse_lists(doc).unwrap();
        assert_eq!(d.render(), doc);
        let l = d.members[0].body.as_ref().unwrap();
        let keys: Vec<_> = l.members.iter().map(|e| e.key.as_str()).collect();
        assert_eq!(keys, ["- name:a b", "- uses: x"]);
        let item = l.members[1].body.as_ref().unwrap();
        assert_eq!(item.members[0].text, "\n  - uses: x\n");
        assert!(item.members[1].body.is_none(), "an item is no mapping");
        // What neither reads.
        for bad in [
            "a: &x 1\n",
            "a: *x\n",
            "\"a: b\": *x\n",
            "a: !t 1\n",
            "- a: 1\n",
            "a: |+\n  x\n",
            "{{ x }}\n",
            "a: 1\n---\nb: 1\n",
            "a: 1\na: 2\n",
        ] {
            assert!(parse_lists(bad).is_none(), "{bad}");
        }
        // Lists that stay one value.
        for l in [
            "- a",
            "- name: a\n- name: a",
            "- name: [a]\n",
            "- - a: 1",
            "  - a: 1\n - b: 1",
            "-\n  a: 1",
        ] {
            let doc = format!("l:\n{l}\n");
            assert!(
                parse_lists(&doc).unwrap().members[0].body.is_none(),
                "{doc}"
            );
        }
    }

    #[test]
    fn closed_quotes_and_block_scalars_still_parse() {
        for good in [
            "a: \"x\" # c\n",
            "b: 'it''s'\n",
            "c: \"q\\\"z\"\n",
            "d: [\"x, y\", 'z'] # 'open\n",
            "\"k: v\": 1\n",
            "run: echo \"a: b\n",
            "steps:\n- run: |\n    python -c '\n    print(1)\n    '\n\n    echo \"hi\n",
            "script: >\n  \"open\n",
        ] {
            assert!(parse(good).is_some(), "{good}");
        }
    }

    #[test]
    fn unclosed_quote_never_merges_clean() {
        let b = "a: \"x\nb: 1\"\n";
        let o = "a: \"x\nb: 2\"\n";
        let t = "a: \"x\nb: 1\"\nc: 3\n";
        assert_eq!(merge(b, o, t), Structured::Unsupported);
        assert_eq!(
            merge_config(b, o, t, line::DiffAlgorithm::default()),
            Structured::Unsupported
        );
        if let Structured::Clean(text) = gha(b, o, t) {
            let lines = git(b, o, t);
            assert!(lines.is_clean());
            assert_eq!(text, lines.text);
        }
    }

    #[test]
    fn same_key_different_values_conflicts() {
        let base = "jobs:\n  build:\n    runs-on: ubuntu-22.04\n";
        let cases = [
            (
                "jobs:\n  build:\n    runs-on: ubuntu-24.04\n",
                "jobs:\n  build:\n    runs-on: macos-latest\n",
            ),
            // changed on one side, removed on the other
            ("jobs:\n  build:\n    runs-on: ubuntu-24.04\n", "jobs: {}\n"),
            // same new key with different values
            (
                "jobs:\n  build:\n    runs-on: ubuntu-22.04\n    timeout-minutes: 5\n",
                "jobs:\n  build:\n    runs-on: ubuntu-22.04\n    timeout-minutes: 9\n",
            ),
        ];
        for (ours, theirs) in cases {
            assert!(merge(base, ours, theirs).is_conflict(), "{ours}");
            assert!(merge(base, theirs, ours).is_conflict(), "{theirs}");
        }
    }

    #[test]
    fn nested_keys_merge_and_keep_comments() {
        let base = "env:\n  A: 1\njobs:\n  build:\n    runs-on: x\n";
        let ours = "env:\n  A: 1\n  # why B\n  B: 2\njobs:\n  build:\n    runs-on: x\n    timeout-minutes: 5\n";
        let theirs =
            "env:\n  A: 1\n  C: 3\njobs:\n  build:\n    runs-on: y\n  lint:\n    runs-on: x\n";
        assert_eq!(
            clean(base, ours, theirs),
            "env:\n  A: 1\n  # why B\n  B: 2\n  C: 3\njobs:\n  build:\n    runs-on: y\n    timeout-minutes: 5\n  lint:\n    runs-on: x\n"
        );
    }

    #[test]
    fn sequences_merge_as_lines() {
        let base = "steps:\n  - a\n  - b\n  - c\n";
        let ours = "steps:\n  - a0\n  - b\n  - c\n";
        let theirs = "steps:\n  - a\n  - b\n  - c0\n";
        assert_eq!(clean(base, ours, theirs), "steps:\n  - a0\n  - b\n  - c0\n");
        let ours = "steps:\n  - a\n  - b\n  - c\n  - d\n";
        let theirs = "steps:\n  - a\n  - b\n  - c\n  - e\n";
        assert!(merge(base, ours, theirs).is_conflict());
    }

    /// The `fixtures/yaml/<case>` files and the full merge of each, as the
    /// merge driver runs it on that case's path.
    fn fixture(case: &str) -> ([String; 3], crate::merge::MergeReport) {
        let dir = crate::test_support::manifest_dir()
            .join("src/structured/fixtures/yaml")
            .join(case);
        let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap();
        let path = read("path");
        let [b, o, t] = [read("base"), read("ours"), read("theirs")];
        let r = crate::merge::merge_files_report(
            std::path::Path::new(path.trim()),
            &b,
            &o,
            &t,
            &crate::merge::MergeOptions::default(),
        )
        .unwrap();
        ([b, o, t], r)
    }

    fn git(b: &str, o: &str, t: &str) -> line::LineMerge {
        line::merge_lines(b, o, t, &line::Labels::default())
    }

    fn gha(b: &str, o: &str, t: &str) -> Structured {
        merge_gha(b, o, t, line::DiffAlgorithm::default())
    }

    /// yonk-slg.59: two branches each add a different job (and touch
    /// different keys of the same job and of `on:`): clean, with ours'
    /// comments and layout intact, where git's line merge conflicts.
    #[test]
    fn gha_parallel_jobs_merge_clean() {
        let ([b, o, t], r) = fixture("gha_parallel_jobs");
        assert!(!git(&b, &o, &t).is_clean());
        let text = r.outcome.text();
        assert_eq!(r.outcome.conflicts(), 0, "{text}");
        assert!(text.contains("\n  # Unit tests, on every OS we ship.\n  test:\n"));
        assert!(text.contains("# Keep the default token read-only.\n"));
        assert!(text.contains("    timeout-minutes: 15\n"));
        assert!(text.contains("  workflow_dispatch:\n"));
        let at = |k: &str| text.find(k).unwrap();
        assert!(at("  build:") < at("  test:") && at("  test:") < at("  lint:"));
    }

    /// The same job changed differently on both sides conflicts on that
    /// job alone: the clash names it, and the rest (ours' new job, theirs'
    /// new trigger) merges around the one hunk.
    #[test]
    fn gha_same_job_conflicts_on_that_job_only() {
        let ([b, o, t], r) = fixture("gha_same_job_conflict");
        assert_eq!(gha(&b, &o, &t).clash_key(), Some("jobs.build.steps"));
        assert_eq!(r.outcome.conflicts(), 1, "{r:?}");
        let text = r.outcome.text();
        let hunk = &text[text.find("<<<<<<<").unwrap()..text.find(">>>>>>>").unwrap()];
        assert!(hunk.contains("--release") && hunk.contains("--all-features"));
        assert!(!hunk.contains("docs:") && !hunk.contains("workflow_dispatch"));
        assert!(text.contains("  docs:\n") && text.contains("  workflow_dispatch:\n"));
        assert!(r.outcome.conflicts() <= git(&b, &o, &t).conflicts);
    }

    /// The pin rule still runs: the same action bumped on both sides clashes
    /// key-wise (one `steps:` line), and `gha_pins` takes the higher tag.
    #[test]
    fn gha_pin_bumps_still_resolve() {
        let wf = |name: &str, pin: &str| {
            format!("name: {name}\non: push\njobs:\n  b:\n    runs-on: x\n    steps:\n      - uses: actions/checkout@{pin}\n      - run: make\n")
        };
        let (b, o, t) = (
            wf("CI", "v4.1.0"),
            wf("CI", "v4.1.1"),
            wf("Build", "v4.2.0"),
        );
        assert!(merge(&b, &o, &t).is_conflict());
        assert_eq!(gha(&b, &o, &t), Structured::Clean(wf("Build", "v4.2.0")));
    }

    /// A workflow with `jobs: {build}`, each side adding its own job after
    /// `build`, with `build`'s steps as given.
    fn wf_jobs(steps: &str, extra: &[&str]) -> String {
        let mut s = format!("name: CI\non: push\njobs:\n  build:\n    runs-on: ubuntu-latest\n    steps:\n{steps}      - run: make\n");
        for j in extra {
            s.push_str(&format!(
                "  {j}:\n    runs-on: ubuntu-latest\n    steps:\n      - run: make {j}\n"
            ));
        }
        s
    }

    fn checkout(pin: &str) -> String {
        format!("      - uses: actions/checkout@{pin}\n")
    }

    /// yonk-eqcm: ours adds job `a`, theirs adds job `b`, and both bump
    /// `actions/checkout@v3` (to v4 and v4.1): clean, both jobs, @v4.1,
    /// where neither the key merge alone nor the whole-file pin rule is.
    #[test]
    fn gha_pin_bump_and_parallel_jobs_merge_clean() {
        let b = wf_jobs(&checkout("v3"), &[]);
        let o = wf_jobs(&checkout("v4"), &["a"]);
        let t = wf_jobs(&checkout("v4.1"), &["b"]);
        let want = wf_jobs(&checkout("v4.1"), &["a", "b"]);
        assert!(merge(&b, &o, &t).is_conflict());
        assert!(!matches!(
            gha_pins::merge_with(&b, &o, &t, line::DiffAlgorithm::default()),
            Structured::Clean(_)
        ));
        assert_eq!(gha(&b, &o, &t), Structured::Clean(want.clone()));
        // Either way round (job order follows ours), and the full driver.
        let swapped = wf_jobs(&checkout("v4.1"), &["b", "a"]);
        assert_eq!(gha(&b, &t, &o), Structured::Clean(swapped));
        let r = crate::merge::merge_files_report(
            std::path::Path::new(".github/workflows/ci.yml"),
            &b,
            &o,
            &t,
            &crate::merge::MergeOptions::default(),
        )
        .unwrap();
        assert_eq!(r.outcome, crate::merge::MergeOutcome::Clean(want));

        // A job-level `uses:` (a reusable workflow) bumped on both sides.
        let reuse = |pin: &str, extra: &str| {
            format!("on: push\njobs:\n  call:\n    uses: org/repo/.github/workflows/w.yml@{pin}\n{extra}")
        };
        let (b, o, t) = (
            reuse("v1", ""),
            reuse("v1.1", "  a:\n    runs-on: x\n"),
            reuse("v2", "  b:\n    runs-on: x\n"),
        );
        assert_eq!(
            gha(&b, &o, &t),
            Structured::Clean(reuse("v2", "  a:\n    runs-on: x\n  b:\n    runs-on: x\n"))
        );
    }

    /// The pin resolved inside the key merge is reported once, as the bump
    /// it is; under the `conflict` bump policy it stays a conflict.
    #[test]
    fn gha_pin_bump_inside_key_merge_is_reported_once() {
        let b = wf_jobs(&checkout("v3"), &[]);
        let o = wf_jobs(&checkout("v4"), &["a"]);
        let t = wf_jobs(&checkout("v4.1"), &["b"]);
        let run = |policy| {
            super::super::merge_with_policy(
                super::super::Format::GhaPins,
                &b,
                &o,
                &t,
                line::DiffAlgorithm::default(),
                policy,
            )
        };
        let (s, bumps) = run(bump::BumpPolicy::Higher);
        assert!(matches!(s, Structured::Clean(_)));
        assert_eq!(bumps.len(), 1, "{bumps:?}");
        assert_eq!(bumps[0].key, "actions/checkout");
        assert_eq!(bumps[0].taken_value(), "v4.1");
        let (s, bumps) = run(bump::BumpPolicy::Conflict);
        assert!(!matches!(s, Structured::Clean(_)));
        assert!(bumps.is_empty());
    }

    /// Only a both-sides bump of the same action resolves: different
    /// actions on the same line, a downgrade, or a non-pin edit clashing
    /// with a bump still conflict on the job's steps.
    #[test]
    fn gha_other_clashes_next_to_parallel_jobs_still_conflict() {
        let b = wf_jobs(&checkout("v3"), &[]);
        let cases = [
            // Different actions on the same line.
            (
                wf_jobs("      - uses: actions/setup-node@v4\n", &["a"]),
                wf_jobs(&checkout("v4.1"), &["b"]),
            ),
            // A non-pin edit against a bump.
            (
                wf_jobs("      - run: echo hi\n", &["a"]),
                wf_jobs(&checkout("v4.1"), &["b"]),
            ),
            // A `with:` added on the bumped step on one side.
            (
                wf_jobs(
                    &format!("{}        with:\n          depth: 0\n", checkout("v4")),
                    &["a"],
                ),
                wf_jobs(&checkout("v4.1"), &["b"]),
            ),
            // A downgrade on one side.
            (
                wf_jobs(&checkout("v2"), &["a"]),
                wf_jobs(&checkout("v4.1"), &["b"]),
            ),
        ];
        for (o, t) in &cases {
            let s = gha(&b, o, t);
            assert!(!matches!(s, Structured::Clean(_)), "{o}\n{t}\n{s:?}");
            let r = crate::merge::merge_files_report(
                std::path::Path::new(".github/workflows/ci.yml"),
                &b,
                o,
                t,
                &crate::merge::MergeOptions::default(),
            )
            .unwrap();
            assert!(r.outcome.conflicts() >= 1, "{o}\n{t}\n{r:?}");
        }
        // Compose files never use the pin rule, even inside the key merge.
        let (o, t) = (
            wf_jobs(&checkout("v4"), &["a"]),
            wf_jobs(&checkout("v4.1"), &["b"]),
        );
        assert!(merge_config(&b, &o, &t, line::DiffAlgorithm::default()).is_conflict());
    }

    /// YAML outside the supported subset goes to the pin rule and then the
    /// line merge, as before; a key-level clash that git's line merge lines
    /// up is left to git, unless git's text then holds a key twice.
    #[test]
    fn gha_falls_back_and_never_conflicts_more_than_git() {
        let ([b, o, t], _) = fixture("gha_parallel_jobs");
        let anchored = o.replace("runs-on: ${{ matrix.os }}", "runs-on: &os ubuntu-latest");
        assert_eq!(gha(&b, &anchored, &t), Structured::Unsupported);
        assert_eq!(gha(&b, "a: 1", &t), Structured::Unsupported);

        // Ours re-indents a map that theirs adds to: never joined.
        let b = "jobs:\n    build:\n        runs-on: x\n";
        let o = "jobs:\n  build:\n    runs-on: x\n";
        let t = "jobs:\n    build:\n        runs-on: x\n        timeout-minutes: 5\n";
        assert_eq!(merge(b, o, t), Structured::Unsupported);
        assert_eq!(gha(b, o, t), Structured::Unsupported);
        let t = "jobs:\n    build:\n        env:\n            A: 1\n        runs-on: x\n";
        assert_eq!(gha(b, o, t), Structured::Unsupported);

        // The same key added on both sides at places git keeps apart: its
        // clean merge has the key twice (yonk-q8wo6).
        let (b, o, t) = (
            "a: 1\nm: 1\nz: 1\n",
            "x: 1\na: 1\nm: 1\nz: 1\n",
            "a: 1\nm: 1\nz: 1\nx: 2\n",
        );
        assert!(merge(b, o, t).is_conflict());
        assert!(git(b, o, t).is_clean());
        assert_eq!(gha(b, o, t).clash_key(), Some("x"));
    }

    /// The bead's fixtures (`tests/fixtures/data/github_workflow_*`): the
    /// files and the full merge of each, on that case's path.
    fn data_fixture(case: &str) -> ([String; 3], crate::merge::MergeReport) {
        let dir = crate::test_support::manifest_dir()
            .join("tests/fixtures/data")
            .join(case);
        let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap();
        let path = read("path");
        let [b, o, t] = [read("base"), read("ours"), read("theirs")];
        let r = crate::merge::merge_files_report(
            std::path::Path::new(path.trim()),
            &b,
            &o,
            &t,
            &crate::merge::MergeOptions::default(),
        )
        .unwrap();
        ([b, o, t], r)
    }

    /// yonk-slg.6.3: two branches add different jobs (and change different
    /// keys of `on:`, `env:` and the shared job): clean, byte for byte,
    /// where git's line merge conflicts.
    #[test]
    fn github_workflow_parallel_jobs_merge_clean() {
        let case = "github_workflow_parallel_jobs";
        let ([b, o, t], r) = data_fixture(case);
        assert!(!git(&b, &o, &t).is_clean(), "git conflicts here");
        let want = std::fs::read_to_string(
            crate::test_support::manifest_dir()
                .join("tests/fixtures/data")
                .join(case)
                .join("expected"),
        )
        .unwrap();
        assert_eq!(
            r.outcome,
            crate::merge::MergeOutcome::Clean(want.clone()),
            "{r:?}"
        );
        assert_eq!(merge(&b, &o, &t), Structured::Clean(want.clone()));
        // Symmetric: theirs' job first when the sides swap.
        let swapped = gha(&b, &t, &o);
        assert!(matches!(swapped, Structured::Clean(_)), "{swapped:?}");
    }

    /// yonk-slg.6.3: the same key (`jobs.test.timeout-minutes`) set to two
    /// values is a conflict on that key, never a clean merge; the rest
    /// (ours' new `docs` job) stays outside the hunk.
    #[test]
    fn github_workflow_same_key_conflicts() {
        let ([b, o, t], r) = data_fixture("github_workflow_same_key_conflict");
        assert_eq!(
            merge(&b, &o, &t).clash_key(),
            Some("jobs.test.timeout-minutes")
        );
        assert!(gha(&b, &o, &t).is_conflict());
        assert!(gha(&b, &t, &o).is_conflict());
        assert_eq!(r.outcome.conflicts(), 1, "{r:?}");
        let text = r.outcome.text();
        let hunk = &text[text.find("<<<<<<<").unwrap()..text.find(">>>>>>>").unwrap()];
        assert!(hunk.contains("timeout-minutes: 20") && hunk.contains("timeout-minutes: 45"));
        assert!(!hunk.contains("docs:"));
        assert!(r.outcome.conflicts() <= git(&b, &o, &t).conflicts);
    }

    /// Anchors, aliases, tabs and top-level flow mappings are outside the
    /// subset: the key merge declines and the line merge runs.
    #[test]
    fn unsupported_constructs_fall_back_to_lines() {
        let base = "services:\n  web:\n    image: a\n";
        let ours = "services:\n  web:\n    image: a\n  db:\n    image: pg\n";
        for bad in [
            "x-common: &common\n  restart: always\nservices:\n  web:\n    <<: *common\n    image: a\n",
            "services:\n  web: &w\n    image: a\n",
            "services:\n  web:\n    image: a\n  api: *w\n",
            "services:\n\tweb:\n    image: a\n",
            "{services: {web: {image: a}}}\n",
            "services:\n  web:\n    image: a\n    ports: [*p]\n",
            "services:\n  web:\n    image: a\n    x: {a: &p 80}\n",
            "services:\n  web:\n    image: a\n    x:\n      - [1, *p]\n",
        ] {
            assert_eq!(merge(base, ours, bad), Structured::Unsupported, "{bad}");
            assert_eq!(merge(base, bad, ours), Structured::Unsupported, "{bad}");
        }
        // A flow mapping as one key's value is atomic: one side's change
        // merges, both sides changing it is a conflict, never a join.
        let flow = "services:\n  web:\n    image: a\n    labels: {a: b}\n";
        assert!(matches!(merge(base, ours, flow), Structured::Clean(_)));
        let flow_all = "services: {web: {image: b}}\n";
        assert!(merge(base, ours, flow_all).is_conflict());
    }

    #[test]
    fn compose_names() {
        for (name, want) in [
            ("docker-compose.yml", true),
            ("docker-compose.yaml", true),
            ("compose.yml", true),
            ("compose.yaml", true),
            ("docker-compose.override.yml", true),
            ("compose.prod.yaml", true),
            ("compose..yml", false),
            ("compose.", false),
            ("compose.json", false),
            ("composer.yml", false),
            ("docker-compose-dev.yml", false),
            ("my-compose.yml", false),
            ("compose.yml.bak", false),
            (".yml", false),
        ] {
            assert_eq!(is_compose_name(name), want, "{name}");
        }
    }

    /// yonk-7v72: Compose files have their own format, which skips the
    /// GitHub Actions `uses:` pin rule: a `uses:`-shaped value bumped to two
    /// refs takes the higher one in a workflow but stays a conflict (on its
    /// key) in a Compose file, through the merge driver too.
    #[test]
    fn compose_skips_the_uses_pin_rule() {
        use super::super::{format_for, Format};
        let doc = |pin: &str| {
            format!("services:\n  ci:\n    image: x\n    uses: actions/checkout@{pin}\n")
        };
        let (base, ours, theirs) = (doc("v3"), doc("v4"), doc("v5"));
        assert!(!git(&base, &ours, &theirs).is_clean());
        assert_eq!(gha(&base, &ours, &theirs), Structured::Clean(doc("v5")));
        let compose = std::path::Path::new("docker-compose.yml");
        assert_eq!(format_for(compose), Some(Format::YamlConfig));
        let r = super::super::merge(Format::YamlConfig, &base, &ours, &theirs);
        assert_eq!(r.clash_key(), Some("services.ci.uses"), "{r:?}");
        let r = crate::merge::merge_files_report(
            compose,
            &base,
            &ours,
            &theirs,
            &crate::merge::MergeOptions::default(),
        )
        .unwrap();
        assert!(r.outcome.conflicts() > 0, "{r:?}");
        // The same file as a workflow takes the higher pin.
        let r = crate::merge::merge_files_report(
            std::path::Path::new(".github/workflows/ci.yml"),
            &base,
            &ours,
            &theirs,
            &crate::merge::MergeOptions::default(),
        )
        .unwrap();
        assert_eq!(r.outcome, crate::merge::MergeOutcome::Clean(doc("v5")));
    }

    #[test]
    fn compose_reordering_ports_cannot_restore_a_deleted_port() {
        let base = "services:\n  web:\n    ports:\n      - a\n      - b\n";
        let ours = "services:\n  web:\n    ports:\n      - b\n      - a\n";
        let theirs = "services:\n  web:\n    ports:\n      - b\n";
        for alg in [line::DiffAlgorithm::Myers, line::DiffAlgorithm::Histogram] {
            assert!(merge_config(base, ours, theirs, alg).is_conflict());
            // Moving and replacing a while the other side deletes it.
            let changed = ours.replace("- a", "- c");
            assert!(merge_config(base, &changed, theirs, alg).is_conflict());
        }
    }

    #[test]
    fn compose_conflicting_environment_additions_at_opposite_ends() {
        let base = "services:\n  web:\n    environment:\n      - A=0\n";
        let ours = base.replace("- A=0", "- B=1\n      - A=0");
        let theirs = format!("{base}      - B=2\n");
        assert!(git(base, &ours, &theirs).is_clean());
        assert!(merge_config(base, &ours, &theirs, line::DiffAlgorithm::default()).is_conflict());
    }

    #[test]
    fn compose_config_defers_to_the_line_merge() {
        let cfg = |b: &str, o: &str, t: &str| merge_config(b, o, t, line::DiffAlgorithm::default());
        // Anchors: unsupported.
        let base = "x-env: &env\n  A: 1\nservices:\n  web:\n    environment: *env\n";
        let ours = "x-env: &env\n  A: 2\nservices:\n  web:\n    environment: *env\n";
        assert_eq!(cfg(base, ours, base), Structured::Unsupported);
        // The same key changed on both sides in lines git keeps apart.
        let base = "services:\n  web:\n    command:\n      - a\n      - b\n      - c\n      - d\n";
        let ours = "services:\n  web:\n    command:\n      - A\n      - b\n      - c\n      - d\n";
        let theirs =
            "services:\n  web:\n    command:\n      - a\n      - b\n      - c\n      - D\n";
        assert!(git(base, ours, theirs).is_clean());
        assert!(!matches!(cfg(base, ours, theirs), Structured::Conflict(_)));
    }

    /// docker-compose.yml: two branches add different services (and
    /// different keys of the same service) and merge clean through the
    /// merge driver, where git's line merge conflicts; the same key set to
    /// two values conflicts, on that service.
    #[test]
    fn compose_services_merge_by_key() {
        let base = "services:\n  web:\n    image: nginx:1.25\n    ports:\n      - \"80:80\"\n";
        let ours = "services:\n  web:\n    image: nginx:1.25\n    ports:\n      - \"80:80\"\n    restart: always\n  db:\n    image: postgres:16\n";
        let theirs = "services:\n  web:\n    image: nginx:1.27\n    ports:\n      - \"80:80\"\n  cache:\n    image: redis:7\n";
        assert!(!git(base, ours, theirs).is_clean());
        let path = std::path::Path::new("deploy/docker-compose.yml");
        let r = crate::merge::merge_files_report(
            path,
            base,
            ours,
            theirs,
            &crate::merge::MergeOptions::default(),
        )
        .unwrap();
        assert_eq!(
            r.outcome,
            crate::merge::MergeOutcome::Clean(
                "services:\n  web:\n    image: nginx:1.27\n    ports:\n      - \"80:80\"\n    restart: always\n  db:\n    image: postgres:16\n  cache:\n    image: redis:7\n".into()
            )
        );
        let theirs = "services:\n  web:\n    image: nginx:1.25\n    ports:\n      - \"80:80\"\n    restart: unless-stopped\n";
        let ours = "services:\n  web:\n    image: nginx:1.25\n    ports:\n      - \"80:80\"\n    restart: always\n";
        assert_eq!(
            merge_config(base, ours, theirs, line::DiffAlgorithm::default()).clash_key(),
            Some("services.web.restart")
        );
        let r = crate::merge::merge_files_report(
            path,
            base,
            ours,
            theirs,
            &crate::merge::MergeOptions::default(),
        )
        .unwrap();
        assert!(r.outcome.conflicts() > 0, "{r:?}");
    }
}
