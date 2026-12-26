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
//! added line claims, and both sides may not claim the same thing. [`Names`]
//! counts the names a whole version gives to tables, constraints and unique
//! keys, also those Prisma makes up, as `@@map` renames these far away. The
//! conflict also stays when one side adds a setting, when one side ignores a
//! model that the other adds a field or relation to, when both add what may be
//! the clustered index or the shard key of one table, an index on the same
//! fields, or a field of a composite type to composite types, and when both add
//! a foreign key where Prisma refuses cycles of relations, or may do so because
//! the datasource is in another file.
//!
//! [`scan`] reads one statement per line, and gives up on anything else.

use std::collections::{HashMap, HashSet};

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
    let (base, our_scan, their_scan) = (scan(base)?, scan(ours)?, scan(theirs)?);
    let ours = Side::new(&base, &our_scan)?;
    let theirs = Side::new(&base, &their_scan)?;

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
    // A setting can change what Prisma accepts anywhere in the file.
    let setting = |line: &&Line<'_>| matches!(line.role, Role::Setting(_));
    if our_lines.iter().chain(&their_lines).any(setting)
        || touches_ignored(&our_lines, &their_lines)
        || touches_ignored(&their_lines, &our_lines)
        || (refuses_cycles(&result)
            && our_lines.iter().any(|line| line.has_foreign_key())
            && their_lines.iter().any(|line| line.has_foreign_key()))
    {
        return None;
    }
    let (our_names, their_names) = (names(&our_scan, &enums)?, names(&their_scan, &enums)?);
    let count = |names: &Names<'_>, name| names.get(name).copied().unwrap_or(0);
    // More often than on either side: each side added one.
    if names(&result, &enums)?
        .iter()
        .any(|(name, &n)| n > 1 && n > count(&our_names, name).max(count(&their_names, name)))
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

/// Whether `added` ignores a model that `other` adds a field to, or a field of
/// its type: Prisma refuses a relation to an ignored model unless the field is
/// ignored too, and `@ignore` on a field in one.
fn touches_ignored(added: &[&Line<'_>], other: &[&Line<'_>]) -> bool {
    added
        .iter()
        .filter(|line| matches!(&line.role, Role::BlockAttr(attr) if attr.name == "ignore"))
        .filter_map(|line| line.block)
        .any(|(keyword, model)| {
            other.iter().any(|line| match line.role {
                Role::Field { ty, .. } => line.block == Some((keyword, model)) || ty == model,
                _ => false,
            })
        })
}

/// Whether Prisma refuses, or may refuse, cycles of relations in this schema,
/// of which each side may add a part. Without a provider here, the datasource
/// may be in another file of the schema, so that is unknown.
fn refuses_cycles(lines: &[Line<'_>]) -> bool {
    let provider = |line: &Line<'_>| {
        matches!(line.block, Some(("datasource", _)))
            && matches!(line.role, Role::Setting("provider"))
    };
    if !lines.iter().any(provider) {
        return true;
    }
    lines.iter().any(|line| match line.role {
        Role::Setting("relationMode" | "referentialIntegrity") => true,
        Role::Setting("provider") => ["\"sqlserver\"", "\"mongodb\""]
            .iter()
            .any(|provider| line.norm.contains(provider)),
        _ => false,
    })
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
    if line.attrs().iter().any(Attr::may_cluster) {
        claims.push((line.block, "clustered", String::new()));
    }
    // A table has one, given by `@shardKey` or `@@shardKey`.
    if line.attrs().iter().any(|a| a.name == "shardKey") {
        claims.push((line.block, "shard key", String::new()));
    }
    match &line.role {
        // Else the merge would hold it twice.
        Role::Comment => claims.push((line.block, "comment", line.norm.clone())),
        // Prisma allows one.
        Role::Open if matches!(line.block, Some(("datasource", _))) => {
            claims.push((None, "datasource", String::new()));
        }
        Role::BlockAttr(attr) => {
            claims.push((line.block, "@@", attr.name.to_owned()));
            // MongoDB allows one index on the same fields, of whatever kind.
            // Their order is left out, to be safe; `names` refuses a list that
            // can't be read.
            if matches!(attr.name, "index" | "unique" | "fulltext") {
                if let Some(mut fields) = field_list(attr.args) {
                    fields.sort_unstable();
                    claims.push((line.block, "index", fields.join(" ")));
                }
            }
        }
        Role::Field {
            name, ty, attrs, ..
        } => {
            claims.extend(columns(name, attrs).map(|c| (line.block, "column", c)));
            // Two relations to one model need names that tell them apart.
            if !SCALARS.contains(ty) && !enums.contains(ty) {
                claims.push((line.block, "relation", (*ty).to_owned()));
                // Prisma refuses a cycle of composite types, and each side may
                // add a part of one, in different blocks.
                if matches!(line.block, Some(("type", _))) {
                    claims.push((None, "composite", String::new()));
                }
            }
            // Some databases allow one in a table.
            if attrs.iter().any(|a| a.args.contains("autoincrement")) {
                claims.push((line.block, "autoincrement", String::new()));
            }
        }
        Role::Value { name, attrs } => {
            claims.extend(columns(name, attrs).map(|c| (line.block, "column", c)));
        }
        Role::Blank | Role::Open | Role::Close | Role::Setting(_) => {}
    }
    claims
}

/// How many lines of one version give each name: with a block, a name the
/// Prisma client uses in that model; without one, a name in the database.
type Names<'a> = HashMap<(Option<Block<'a>>, String), usize>;

/// The longest identifiers of the databases that cut a made-up name: Postgres
/// and CockroachDB, MySQL, SQL Server. The last one stands for no limit.
const LIMITS: [usize; 4] = [63, 64, 128, usize::MAX];

/// `None` when a name can't be read with certainty.
fn names<'a>(lines: &[Line<'a>], enums: &HashSet<&str>) -> Option<Names<'a>> {
    let mut tables = HashMap::new();
    let mut columns = HashMap::new();
    for line in lines {
        match &line.role {
            Role::BlockAttr(attr) if attr.name == "map" => {
                tables.insert(line.block, string(attr.args)?);
            }
            Role::Field { name, attrs, .. } => {
                columns.insert((line.block, *name), mapped(name, attrs));
            }
            _ => {}
        }
    }

    let mut names = Names::new();
    for line in lines {
        let mut database = HashSet::new();
        let mut client = HashSet::new();
        let model = line.block.map_or("", |(_, name)| name);
        let table = tables.get(&line.block).copied().unwrap_or(model);
        // The name Prisma makes up for a constraint on `fields`.
        let default = |fields: &[&str], suffix: &str| {
            let mut stem = table.to_owned();
            for field in fields {
                stem.push('_');
                stem.push_str(columns.get(&(line.block, *field))?);
            }
            Some(LIMITS.map(|limit| {
                let mut end = stem.len().min(limit - suffix.len());
                while !stem.is_char_boundary(end) {
                    end -= 1;
                }
                format!("{}{suffix}", stem.get(..end).unwrap_or(&stem))
            }))
        };
        match &line.role {
            Role::Open => {
                database.insert(model.to_owned());
            }
            Role::BlockAttr(attr) => {
                let map = named_string(attr.args, "map")?;
                let name = named_string(attr.args, "name")?;
                database.extend(map.map(str::to_owned));
                if attr.name == "map" {
                    database.insert(table.to_owned());
                }
                let suffix = match attr.name {
                    "id" => "_pkey",
                    "unique" => "_key",
                    "index" | "fulltext" => "_idx",
                    _ => "",
                };
                if !suffix.is_empty() {
                    let fields = field_list(attr.args)?;
                    let key = matches!(attr.name, "id" | "unique");
                    // The name of an index is an old way to write `map`.
                    database.extend(name.map(str::to_owned));
                    if key {
                        // Prisma checks the joined name even beside a custom one.
                        client.insert(fields.join("_"));
                        client.extend(name.map(str::to_owned));
                    }
                    if map.is_none() && (key || name.is_none()) {
                        let columns = if attr.name == "id" { &[] } else { &fields[..] };
                        database.extend(default(columns, suffix)?);
                    }
                }
            }
            Role::Field {
                name,
                ty,
                list,
                attrs,
            } => {
                client.insert((*name).to_owned());
                let relation = attrs.iter().find(|a| a.name == "relation");
                if *list && !SCALARS.contains(ty) && !enums.contains(ty) {
                    // Two lists share a join table with the relation's name.
                    let given = match relation {
                        Some(attr) => match named_string(attr.args, "name")? {
                            None => match positional(attr.args) {
                                Some(value) => Some(string(value)?),
                                None => None,
                            },
                            given => given,
                        },
                        None => None,
                    };
                    let (a, b) = (model.min(ty), model.max(ty));
                    database
                        .insert(given.map_or_else(|| format!("_{a}To{b}"), |g| format!("_{g}")));
                }
                for attr in attrs {
                    if let Some(map) = named_string(attr.args, "map")? {
                        database.insert(map.to_owned());
                        continue;
                    }
                    database.extend(match attr.name {
                        "id" => default(&[], "_pkey")?,
                        "unique" => default(&[*name], "_key")?,
                        "default" => default(&[*name], "_df")?,
                        "relation" if argument(attr.args, "fields").is_some() => {
                            default(&field_list(attr.args)?, "_fkey")?
                        }
                        _ => continue,
                    });
                }
            }
            _ => {}
        }
        // Databases differ on whether case counts.
        let database: HashSet<_> = database.iter().map(|name| name.to_lowercase()).collect();
        let database = database.into_iter().map(|name| (None, name));
        let client = client.into_iter().map(|name| (line.block, name));
        for name in database.chain(client) {
            *names.entry(name).or_default() += 1;
        }
    }
    Some(names)
}

/// The arguments in the brackets `args`, each with its name if it has one.
fn split_arguments(args: &str) -> Vec<(Option<&str>, &str)> {
    let args = args.strip_prefix('(').and_then(|a| a.strip_suffix(')'));
    split(args.unwrap_or(""))
        .into_iter()
        .map(|part| {
            let named = identifier(part)
                .and_then(|(name, rest)| Some((name, rest.trim_matches(BLANK).strip_prefix(':')?)));
            match named {
                Some((name, value)) => (Some(name), value.trim_matches(BLANK)),
                None => (None, part),
            }
        })
        .collect()
}

/// The parts of `text` between commas outside strings and brackets, without
/// padding or empty parts.
fn split(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut start, mut depth, mut in_string) = (0, 0_usize, false);
    let mut chars = text.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '\\' if in_string => {
                chars.next();
            }
            '"' => in_string = !in_string,
            _ if in_string => {}
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.extend(text.get(start..at));
                start = at + 1;
            }
            _ => {}
        }
    }
    parts.extend(text.get(start..));
    parts
        .into_iter()
        .map(|part| part.trim_matches(BLANK))
        .filter(|part| !part.is_empty())
        .collect()
}

/// The value of the argument called `name`.
fn argument<'a>(args: &'a str, name: &str) -> Option<&'a str> {
    split_arguments(args)
        .into_iter()
        .find_map(|(n, value)| (n == Some(name)).then_some(value))
}

/// The first argument without a name.
fn positional(args: &str) -> Option<&str> {
    split_arguments(args)
        .into_iter()
        .find_map(|(name, value)| name.is_none().then_some(value))
}

/// The string given as the argument `name`, if any; `None` when it is not a
/// plain string.
fn named_string<'a>(args: &'a str, name: &str) -> Option<Option<&'a str>> {
    match argument(args, name) {
        Some(value) => string(value).map(Some),
        None => Some(None),
    }
}

/// The fields in `[a, b(sort: Desc)]`, given as `fields` or without a name.
/// `None` for anything else, such as a path into a composite type.
fn field_list(args: &str) -> Option<Vec<&str>> {
    let list = argument(args, "fields").or_else(|| positional(args))?;
    split(list.strip_prefix('[')?.strip_suffix(']')?)
        .into_iter()
        .map(|field| {
            let (name, rest) = identifier(field)?;
            (rest.is_empty() || rest.starts_with('(')).then_some(name)
        })
        .collect()
}

/// The database name of a field or enum value.
fn mapped<'a>(name: &'a str, attrs: &[Attr<'a>]) -> &'a str {
    let map = attrs.iter().find(|a| a.name == "map");
    map.and_then(|a| string(a.args)).unwrap_or(name)
}

/// The names of a field or enum value, as they are compared: Prisma refuses a
/// `@map` to the name of another field, even if that one is mapped too.
fn columns(name: &str, attrs: &[Attr<'_>]) -> [String; 2] {
    [name, mapped(name, attrs)].map(str::to_lowercase)
}

/// The first string in `args`, without its quotes; `None` if it has an escape,
/// which could spell a name in another way.
fn string(args: &str) -> Option<&str> {
    let (_, rest) = args.split_once('"')?;
    let (text, _) = rest.split_once('"')?;
    (!text.contains('\\')).then_some(text)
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

    /// Whether it is a relation field that holds the foreign key.
    fn has_foreign_key(&self) -> bool {
        matches!(self.role, Role::Field { .. })
            && self
                .attrs()
                .iter()
                .any(|a| a.name == "relation" && argument(a.args, "fields").is_some())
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
        /// Whether it is `ty[]`.
        list: bool,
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

impl Attr<'_> {
    /// Whether it is or may be the clustered index, of which a table has one:
    /// SQL Server clusters a primary key unless told not to.
    fn may_cluster(&self) -> bool {
        match argument(self.args, "clustered") {
            Some(value) => value != "false",
            None => self.name == "id",
        }
    }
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
    let list = rest.starts_with("[]");
    let rest = ["[]", "?"]
        .iter()
        .find_map(|suffix| rest.strip_prefix(suffix))
        .unwrap_or(rest);
    let attrs = attributes(rest)?;
    Some(Role::Field {
        name,
        ty,
        list,
        attrs,
    })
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
