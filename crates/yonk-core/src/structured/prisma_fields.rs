//! Prisma schemas (`*.prisma`): different fields both sides added at the same
//! place of a model.
//!
//! The caller asks only where git's line merge conflicts, and no later check
//! looks at a clean result, so everything uncertain is
//! [`Structured::Unsupported`], which keeps git's conflict.
//!
//! Lines are compared without their column padding: re-aligned columns are not
//! an edit. Compared like that, both sides may only have added lines; an edit,
//! removal, rename or move anywhere in the file keeps the conflict. Where both
//! added lines at one place, those must be the same lines (kept once) or fields
//! of one `model` with different names (ours first, then theirs). Columns are
//! not aligned again.
//!
//! Two additions may also clash across the file: [`claims`] lists what one
//! added line claims, and both sides may not claim the same thing.
//!
//! [`scan`] reads one statement per line, and gives up on anything else.

use std::collections::HashSet;

use super::Structured;

const BLANK: [char; 2] = [' ', '\t'];

/// The field types that are never a relation.
const SCALARS: [&str; 10] = [
    "BigInt",
    "Boolean",
    "Bytes",
    "DateTime",
    "Decimal",
    "Float",
    "Int",
    "Json",
    "String",
    "Unsupported",
];

/// Merge three versions; [`Structured::Unsupported`] unless the result is
/// certain.
pub(super) fn merge(base: &str, ours: &str, theirs: &str) -> Structured {
    merged(base, ours, theirs).map_or(Structured::Unsupported, Structured::Clean)
}

fn merged(base: &str, ours: &str, theirs: &str) -> Option<String> {
    let (base, ours, theirs) = (scan(base)?, scan(ours)?, scan(theirs)?);
    let ours = Side::new(&base, &ours)?;
    let theirs = Side::new(&base, &theirs)?;

    let mut text = String::new();
    // What only one side added.
    let (mut our_lines, mut their_lines) = (Vec::new(), Vec::new());
    for (i, (o, t)) in ours.runs.iter().zip(&theirs.runs).enumerate() {
        let same = o.len() == t.len() && o.iter().zip(t).all(|(o, t)| o.same(t));
        if !same && !o.is_empty() && !t.is_empty() && !side_by_side(o, t) {
            return None;
        }
        o.iter().for_each(|line| push(&mut text, line.raw));
        if !same {
            t.iter().for_each(|line| push(&mut text, line.raw));
            our_lines.extend(o.iter().copied());
            their_lines.extend(t.iter().copied());
        }
        // Past the last base line there is only the last run.
        if let (Some(b), Some(o), Some(t)) = (base.get(i), ours.kept.get(i), theirs.kept.get(i)) {
            push(&mut text, if o.raw == b.raw { t.raw } else { o.raw });
        }
    }

    // Also refuses a name or a block that both added at different places.
    let result = scan(&text)?;
    let enums: HashSet<&str> = result
        .iter()
        .filter(|line| matches!(line.role, Role::Open))
        .filter_map(|line| line.block)
        .filter_map(|(keyword, name)| (keyword == "enum").then_some(name))
        .collect();
    let claimed: HashSet<Claim<'_>> = our_lines.iter().flat_map(|l| claims(l, &enums)).collect();
    if their_lines
        .iter()
        .flat_map(|l| claims(l, &enums))
        .any(|claim| claimed.contains(&claim))
    {
        return None;
    }
    let mut with_id = HashSet::new();
    for line in &result {
        let ids = line.attrs().iter().filter(|a| a.name == "id").count();
        if ids > 1 || (ids == 1 && !with_id.insert(line.block)) {
            return None;
        }
    }
    Some(text)
}

fn push(text: &mut String, line: &str) {
    text.push_str(line);
    text.push('\n');
}

/// Whether two runs at one place hold only fields of one model, with no name
/// on both sides.
fn side_by_side(ours: &[&Line<'_>], theirs: &[&Line<'_>]) -> bool {
    let block = ours.first().and_then(|line| line.block);
    let in_model = matches!(block, Some(("model", _)));
    let field = |line: &&Line<'_>| line.block == block && matches!(line.role, Role::Field { .. });
    let names: HashSet<_> = ours.iter().filter_map(|line| line.role.name()).collect();
    in_model
        && ours.iter().all(field)
        && theirs.iter().all(field)
        && !theirs
            .iter()
            .filter_map(|line| line.role.name())
            .any(|name| names.contains(name))
}

/// A side as base plus added lines.
struct Side<'l, 'a> {
    /// The side's version of each base line.
    kept: Vec<&'l Line<'a>>,
    /// The lines added before each base line, and after the last one.
    runs: Vec<Vec<&'l Line<'a>>>,
}

impl<'l, 'a> Side<'l, 'a> {
    /// `None` when a base line is missing, so the side did more than add.
    fn new(base: &[Line<'_>], side: &'l [Line<'a>]) -> Option<Self> {
        let mut kept = Vec::with_capacity(base.len());
        let mut runs = Vec::with_capacity(base.len() + 1);
        let mut run = Vec::new();
        for line in side {
            if base.get(kept.len()).is_some_and(|b| b.same(line)) {
                kept.push(line);
                runs.push(std::mem::take(&mut run));
            } else {
                run.push(line);
            }
        }
        runs.push(run);
        (kept.len() == base.len()).then_some(Self { kept, runs })
    }
}

/// Something that only one side may add: the block it is unique in (`None` for
/// the whole file), what it is, and its name.
type Claim<'a> = (Option<Block<'a>>, &'static str, String);

/// What the added `line` claims.
fn claims<'a>(line: &Line<'a>, enums: &HashSet<&str>) -> Vec<Claim<'a>> {
    let mut claims = Vec::new();
    // Databases differ on whether case counts.
    let table = |name: &str| (None, "table or constraint", name.to_lowercase());
    match &line.role {
        // Else the merge would hold it twice.
        Role::Comment => claims.push((line.block, "comment", line.norm.clone())),
        Role::Open => claims.extend(line.block.map(|(_, name)| table(name))),
        Role::BlockAttr(attr) => {
            claims.push((line.block, "@@", attr.name.to_owned()));
            if attr.name == "map" {
                claims.extend(string(attr.args).map(table));
            }
        }
        Role::Field { name, ty, attrs } => {
            claims.push((line.block, "column", column(name, attrs)));
            // Two relations to one model need names that tell them apart.
            if !SCALARS.contains(ty) && !enums.contains(ty) {
                claims.push((line.block, "relation", (*ty).to_owned()));
            }
            // Some databases allow one in a table.
            if attrs.iter().any(|a| a.args.contains("autoincrement")) {
                claims.push((line.block, "autoincrement", String::new()));
            }
        }
        Role::Value { name, attrs } => {
            claims.push((line.block, "column", column(name, attrs)));
        }
        Role::Blank | Role::Close | Role::Setting(_) => {}
    }
    for attr in line.attrs() {
        let mapped = attr.args.split_once("map:").map(|(_, rest)| rest);
        claims.extend(mapped.and_then(string).map(table));
    }
    claims
}

/// The database name of a field or enum value.
fn column(name: &str, attrs: &[Attr<'_>]) -> String {
    let map = attrs.iter().find(|a| a.name == "map");
    map.and_then(|a| string(a.args))
        .unwrap_or(name)
        .to_lowercase()
}

/// The first string in `args`, without its quotes.
fn string(args: &str) -> Option<&str> {
    let (_, rest) = args.split_once('"')?;
    rest.split_once('"').map(|(text, _)| text)
}

/// The keyword and name of a block.
type Block<'a> = (&'a str, &'a str);

struct Line<'a> {
    raw: &'a str,
    /// The line without padding, by which it is compared.
    norm: String,
    /// The block it is in; also set on the lines that open and close it.
    block: Option<Block<'a>>,
    role: Role<'a>,
}

impl<'a> Line<'a> {
    fn same(&self, other: &Line<'_>) -> bool {
        self.block == other.block && self.norm == other.norm
    }

    fn attrs(&self) -> &[Attr<'a>] {
        match &self.role {
            Role::Field { attrs, .. } | Role::Value { attrs, .. } => attrs,
            Role::BlockAttr(attr) => std::slice::from_ref(attr),
            _ => &[],
        }
    }
}

enum Role<'a> {
    Blank,
    Comment,
    Open,
    Close,
    /// `@@index([a])`.
    BlockAttr(Attr<'a>),
    /// `n Int @unique`, in a `model`, `type` or `view`.
    Field {
        name: &'a str,
        ty: &'a str,
        attrs: Vec<Attr<'a>>,
    },
    /// `A @map("a")`, in an `enum`.
    Value {
        name: &'a str,
        attrs: Vec<Attr<'a>>,
    },
    /// `provider = "x"`, in a `datasource` or `generator`.
    Setting(&'a str),
}

impl<'a> Role<'a> {
    /// The name that only one line of a block may have.
    fn name(&self) -> Option<&'a str> {
        match self {
            Role::Field { name, .. } | Role::Value { name, .. } | Role::Setting(name) => Some(name),
            _ => None,
        }
    }
}

/// An attribute without its `@` or `@@`; `args` holds its brackets.
struct Attr<'a> {
    name: &'a str,
    args: &'a str,
}

/// The lines of `text`; `None` when one can't be read with certainty, or a
/// block or a name in a block is repeated.
fn scan(text: &str) -> Option<Vec<Line<'_>>> {
    let mut lines = Vec::new();
    let mut open: Option<Block<'_>> = None;
    let mut blocks = HashSet::new();
    let mut names = HashSet::new();
    for raw in text.strip_suffix('\n')?.split('\n') {
        let (code, norm) = normalize(raw)?;
        let mut block = open;
        let role = if norm.is_empty() {
            Role::Blank
        } else if code.is_empty() {
            Role::Comment
        } else if let Some((keyword, _)) = open {
            if code == "}" {
                open = None;
                Role::Close
            } else {
                let role = statement(keyword, code)?;
                if role.name().is_some_and(|name| !names.insert(name)) {
                    return None;
                }
                role
            }
        } else {
            let (keyword, name) = block_start(code)?;
            // Models, types, views and enums share their names.
            let space = match keyword {
                "datasource" | "generator" => keyword,
                _ => "",
            };
            if !blocks.insert((space, name)) {
                return None;
            }
            names.clear();
            open = Some((keyword, name));
            block = open;
            Role::Open
        };
        lines.push(Line {
            raw,
            norm,
            block,
            role,
        });
    }
    open.is_none().then_some(lines)
}

/// The code of a line without its comment, and the whole line with each run of
/// blanks outside strings and the comment as one space. `None` for a carriage
/// return, a byte order mark, `/*` and an unclosed string.
fn normalize(raw: &str) -> Option<(&str, String)> {
    if raw.contains(['\r', '\u{feff}']) {
        return None;
    }
    let line = raw.trim_matches(BLANK);
    let mut norm = String::with_capacity(line.len());
    let mut chars = line.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        match c {
            '/' => match chars.peek() {
                Some((_, '/')) => {
                    let (code, comment) = line.split_at_checked(at)?;
                    norm.push_str(comment);
                    return Some((code.trim_end_matches(BLANK), norm));
                }
                _ => return None,
            },
            '"' => {
                norm.push(c);
                loop {
                    let (_, c) = chars.next()?;
                    norm.push(c);
                    match c {
                        '"' => break,
                        '\\' => norm.push(chars.next()?.1),
                        _ => {}
                    }
                }
            }
            ' ' | '\t' => {
                if !norm.ends_with(' ') {
                    norm.push(' ');
                }
            }
            _ => norm.push(c),
        }
    }
    Some((line, norm))
}

/// The block that `code` opens: exactly `<keyword> <name> {`.
fn block_start(code: &str) -> Option<Block<'_>> {
    let (keyword, name) = code.strip_suffix('{')?.split_once(BLANK)?;
    let known = ["model", "type", "view", "enum", "datasource", "generator"];
    let (name, rest) = identifier(name.trim_matches(BLANK))?;
    (known.contains(&keyword) && rest.is_empty()).then_some((keyword, name))
}

/// The statement `code` in a block of the kind `keyword`.
fn statement<'a>(keyword: &str, code: &'a str) -> Option<Role<'a>> {
    let settings = matches!(keyword, "datasource" | "generator");
    if let Some(attr) = code.strip_prefix("@@").filter(|_| !settings) {
        let (attr, rest) = attribute(attr)?;
        return rest.is_empty().then_some(Role::BlockAttr(attr));
    }
    let (name, rest) = identifier(code)?;
    let after = rest.trim_start_matches(BLANK);
    if settings {
        let value = after.strip_prefix('=')?.trim_start_matches(BLANK);
        let end = balanced(value, |_| false)?;
        return (end == value.len() && end > 0).then_some(Role::Setting(name));
    }
    if keyword == "enum" {
        let attrs = attributes(rest)?;
        return Some(Role::Value { name, attrs });
    }
    if after.len() == rest.len() || !after.starts_with(char::is_alphabetic) {
        return None;
    }
    let (ty, mut rest) = identifier(after)?;
    if ty == "Unsupported" {
        rest = arguments(rest)?.1;
    }
    let rest = ["[]", "?"]
        .iter()
        .find_map(|suffix| rest.strip_prefix(suffix))
        .unwrap_or(rest);
    let attrs = attributes(rest)?;
    Some(Role::Field { name, ty, attrs })
}

/// The attributes that make up `text`, each after a blank.
fn attributes(mut text: &str) -> Option<Vec<Attr<'_>>> {
    let mut attrs = Vec::new();
    while !text.is_empty() {
        let (attr, rest) = attribute(text.trim_start_matches(BLANK).strip_prefix('@')?)?;
        if !text.starts_with(BLANK) {
            return None;
        }
        attrs.push(attr);
        text = rest;
    }
    Some(attrs)
}

/// The attribute `text` starts with, after its `@`, and what follows it.
fn attribute(text: &str) -> Option<(Attr<'_>, &str)> {
    let end = text
        .find(|c: char| !(is_word(c) || c == '.'))
        .unwrap_or(text.len());
    let (name, rest) = text.split_at_checked(end)?;
    let (args, rest) = if rest.starts_with('(') {
        arguments(rest)?
    } else {
        ("", rest)
    };
    // `@map` without a string would hide the name it gives.
    let named = name != "map" || string(args).is_some();
    (named && !name.is_empty()).then_some((Attr { name, args }, rest))
}

/// The brackets `text` starts with, and what follows them.
fn arguments(text: &str) -> Option<(&str, &str)> {
    if !text.starts_with('(') {
        return None;
    }
    text.split_at_checked(balanced(text, |c| c == ')')?)
}

/// Where the first `last` outside strings and other brackets ends in `text`, or
/// the end of `text`. `None` for a brace or brackets that don't match.
fn balanced(text: &str, last: impl Fn(char) -> bool) -> Option<usize> {
    let mut closers = Vec::new();
    let mut chars = text.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '(' => closers.push(')'),
            '[' => closers.push(']'),
            ')' | ']' => {
                if closers.pop() != Some(c) {
                    return None;
                }
                if closers.is_empty() && last(c) {
                    return Some(at + c.len_utf8());
                }
            }
            '{' | '}' => return None,
            '"' => loop {
                match chars.next()?.1 {
                    '"' => break,
                    '\\' => {
                        chars.next()?;
                    }
                    _ => {}
                }
            },
            _ => {}
        }
    }
    closers.is_empty().then_some(text.len())
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-')
}

/// The identifier `text` starts with, and what follows it.
fn identifier(text: &str) -> Option<(&str, &str)> {
    let end = text.find(|c| !is_word(c)).unwrap_or(text.len());
    (end > 0).then(|| text.split_at_checked(end)).flatten()
}
