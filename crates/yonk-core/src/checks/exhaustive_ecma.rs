//! Part of check 5, [`FindingKind::MissingField`]: one side adds a member to a
//! TypeScript enum or a union, the other adds a `switch` that lists the old
//! members and ends in a `never` check: `default: const x: never = s`,
//! `default: s satisfies never` or `default: return assertNever(s)`. Git merges
//! both clean, but the result no longer compiles (beads yonk-1lp83.100,
//! yonk-1lp83.232 and yonk-1lp83.297).
//!
//! The type must be a top-level enum or type alias of the switch's own file, or
//! a named import, through a relative path, of one that another file of the
//! merge exports where it declares it. The values of an enum must be plain
//! strings and decimal integers, or be implicit after an integer. A union must
//! be made of such literals only, for a `switch (s)`, or of object types written
//! out in it, for a `switch (s.kind)`. Then every object has the property once,
//! required and with one such literal as its type, and at least two of these
//! differ, since TypeScript narrows nothing else.
//!
//! A switch counts only when
//!
//! - its subject is a parameter annotated with exactly that type, or a property
//!   of it (`s.kind`). The parameter is bound once in its function, never
//!   assigned there, nor is anything in it, and not mentioned before the switch,
//!   since any mention may narrow it,
//! - no `return`, `throw`, `break` or `continue`, nor a loop without an end, such
//!   as `while (true)`, stands before it in its block or one around it,
//! - every case is a plain string or integer, or `E.A` or `E["A"]` for an enum,
//! - its `default` starts with a variable of type `never` set to the parameter,
//!   or with `s satisfies never`, alone or in a `return` or a `throw`, or holds
//!   nothing but a call, alone or in a `return` or a `throw`, that passes the
//!   parameter to a function whose parameter there is written `never`,
//! - the clause before `default` can't fall through into it,
//! - it can't be an old check in a form that this module can't read, since the
//!   code was then broken before the merge. So the function, method or other
//!   entity around it is new by its name, or what the base and the side that
//!   adds the member have by that name, in any TypeScript file of the merge, has
//!   no `switch`, `never` or `Record`, and no line that is gone and used the
//!   parameter or its type. Such a line may declare the parameter, and may read
//!   a property of it if the `switch` is on the parameter itself. Nor may the
//!   side that adds the switch have removed or renamed code that names the type,
//!   a `switch` or a `never`, or taken one of the last two, or a `Record` beside
//!   the type, out of code it kept. Nor may code it kept that names the type
//!   have lost a line and now mention the code around the switch, by any name
//!   that an import or new code between them gives it: the line may have been
//!   a check in any form, such as a table with a key for each member. Comments
//!   don't count.
//!
//! The function called may have any name. It must be a top-level `function` of
//! the switch's own file, or a named import, through a relative path, of one
//! that another file exports where it declares it. It has one declaration, no
//! type parameters, and only plain names as parameters; the call has only names
//! and plain literals before the subject, and no spread.
//!
//! That other file is one of the merge or, if none of these has the import's
//! path, an unchanged one from the repository reader ([`RepoFiles`]). The
//! reader is asked only for a new switch that lacks just what the other side
//! added: it lists the directories that the path can mean, then reads the one
//! file that fits. Two that fit, an `index` file beside a `package.json`, a
//! listing that is unknown, or a file that is too large or doesn't parse give no
//! finding.
//!
//! Anything else, or a name bound twice in a file, is unknown, and unknown gives
//! no finding: the merge driver rejects a clean merge that has one.
//!
//! Still missed: a switch added to an old function that has another one or
//! that used the parameter in a line that is gone, or beside code that was moved
//! or removed as above, which includes a new function with a switch that is
//! called from an old one that names the type and lost a line, whatever the
//! line did; a `never` check after another statement of
//! `default`; a call beside any other statement, such as a `break`; a function
//! that is an arrow function or another `const`, a method, a default export, a
//! `declare function`, exported by `export { f }` or through a barrel, or in a
//! file that the merge doesn't change when there is no repository reader; subjects
//! that are no parameter or property of one (`x.y.kind`, `s["kind"]`, `s?.kind`,
//! a local), and optional and defaulted parameters; a `never` check on the
//! property itself (`s.kind satisfies never`); a switch after any other mention
//! of the parameter; a clause before `default` that ends in anything but a jump,
//! such as an `if` and `else` that both return; a union with a member that is
//! named, imported, generic, an intersection or in parentheses, or with a
//! property that is an enum member; types that come through a barrel, a
//! namespace import or a path alias; and a file that has another such switch
//! that was already broken.
//!
//! An accepted limit: a finding may still appear when an old function that
//! already checked the type loses that code and calls the new function holding
//! the switch. The rules above catch most of these. What is left is a check by
//! other means than a `switch`, a `never` or a `Record` (such as a table with a
//! key for each member) that a switch in a new function replaces, if the function
//! it was in doesn't name the type, or reaches the new one only through other old
//! code.
//! So is a new switch that is never reached for another reason than the above,
//! such as a call before it to a function that returns `never`: the side that adds
//! it doesn't compile alone.
//!
//! No syntax tree is read before the entities show that one side changed an
//! enum or a union, and the other side changed a file that names it beside a
//! `switch` and either a `never`, or a `default` and the name of a function of
//! the merge whose text has a `never`, or, with a repository reader, an `import`
//! and new code with a `switch` and a `default`.

use super::keys_ecma::resolves_to;
use super::{
    enum_member_name, is_in_dir, mentions, node_field, plain_string, strip_dup_suffix, walk,
    FileAnalysis, Finding, FindingKind, MergeSide, RepoFiles, BASE, MAX_FILE_BYTES, MERGED, OURS,
    THEIRS,
};
use crate::parse::parse_with_tree;
use crate::{Entity, EntityKind, Language};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use tree_sitter::{Node, Tree};

/// The largest integer JavaScript prints exactly.
const MAX_SAFE_INTEGER: i64 = (1 << 53) - 1;

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    all: &[FileAnalysis],
    opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let files: Vec<&FileAnalysis> = all
        .iter()
        .filter(|f| matches!(f.lang, Language::TypeScript | Language::Tsx))
        .collect();
    // The `never` may be in another file than the `switch`, even an unchanged one.
    let any = |word: &str| files.iter().any(|f| f.src[MERGED].contains(word));
    if !any("switch") || (repo.is_none() && !any("never")) {
        return;
    }
    let mut changed = Vec::new();
    for (home, f) in files.iter().enumerate() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let names = changed_types(f, side.version()).into_iter();
            changed.extend(names.map(|name| (home, side, name)));
        }
    }
    if changed.is_empty() {
        return;
    }
    let helpers = helpers(&files);
    let mut candidates = Vec::new();
    for (home, side, name) in changed {
        let y = side.other().version();
        let users = users(&files, &helpers, name, y, repo.is_some());
        if !users.is_empty()
            && !lost_code(&files, name, y)
            && !declared_elsewhere(&files, opaque, home, name)
        {
            candidates.push(Candidate {
                home,
                name,
                side,
                users,
            });
        }
    }
    if candidates.is_empty() {
        return;
    }
    let homes: HashSet<usize> = candidates.iter().map(|c| c.home).collect();
    let mut world = World {
        files: &files,
        opaque,
        modules: HashMap::new(),
        outside: HashMap::new(),
    };
    for file in candidates
        .iter()
        .flat_map(|c| c.users.iter().copied().chain([c.home]))
    {
        world.read(file, homes.contains(&file));
    }
    let users: BTreeSet<usize> = candidates.iter().flat_map(|c| &c.users).copied().collect();
    for file in world.imported_helpers(&users) {
        world.read(file, false);
    }
    if let Some(repo) = repo {
        world.outside = world.read_outside(&candidates, all, repo);
    }
    for candidate in &candidates {
        world.report(candidate, out);
    }
}

/// The names of the functions of the merge that may have a parameter of type
/// `never`, by their entities alone.
fn helpers<'f>(files: &[&'f FileAnalysis]) -> HashSet<&'f str> {
    let mut out = HashSet::new();
    for f in files.iter().filter(|f| f.src[MERGED].contains("never")) {
        for e in f.entities[MERGED].iter() {
            let text = f.src[MERGED].get(e.span.clone()).unwrap_or("");
            if e.kind == EntityKind::Function
                && text.contains("never")
                && declares(text, "function", &e.name)
            {
                out.insert(e.name.as_str());
            }
        }
    }
    out
}

/// An enum or type alias that `side` changed.
struct Candidate<'s> {
    /// The index of its file.
    home: usize,
    name: &'s str,
    side: MergeSide,
    /// The files the other side changed that may hold a switch on it.
    users: Vec<usize>,
}

/// The enums and unions of literals of `f` that version `x` may have added a
/// member to, by their entities alone.
fn changed_types<'s>(f: &'s FileAnalysis, x: usize) -> BTreeSet<&'s str> {
    let mut out = BTreeSet::new();
    if f.src[BASE] == f.src[x] {
        return out;
    }
    let text = |v: usize, span: &std::ops::Range<usize>| f.src[v].get(span.clone()).unwrap_or("");
    let mut before: HashMap<(EntityKind, &str), &str> = HashMap::new();
    let mut names = HashSet::new();
    for e in f.entities[BASE].iter() {
        before.insert(e.key(), text(BASE, &e.span));
        if matches!(e.kind, EntityKind::Type | EntityKind::Class) {
            names.insert(e.name.as_str());
        }
    }
    let enums: HashSet<&str> = f.entities[x]
        .iter()
        .filter(|e| e.kind == EntityKind::Class)
        .filter(|e| declares(text(x, &e.span), "enum", &e.name))
        .map(|e| e.name.as_str())
        .collect();
    for e in f.entities[x].iter() {
        let name = e.name.as_str();
        match e.kind {
            EntityKind::Type if names.contains(name) => {
                let now = text(x, &e.span);
                let literal = |c: char| matches!(c, '"' | '\'') || c.is_ascii_digit();
                let union = || declares(now, "type", name) && now.contains(literal);
                if before.get(&e.key()) != Some(&now) && (declares(now, "enum", name) || union()) {
                    out.insert(name);
                }
            }
            // The parser splits an enum with only explicit values.
            EntityKind::Method if !before.contains_key(&e.key()) => {
                if let Some((owner, _)) = name.split_once('.') {
                    if enums.contains(owner) && names.contains(owner) {
                        out.insert(owner);
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// The files that version `y` changed and whose merged text may hold a
/// `switch` with a `never` check on the type `name`, its own or by a call to
/// one of `helpers` or, if `outside`, to a function of an unchanged file.
fn users(
    files: &[&FileAnalysis],
    helpers: &HashSet<&str>,
    name: &str,
    y: usize,
    outside: bool,
) -> Vec<usize> {
    let calls = |text: &str| text.contains("default") && helpers.iter().any(|h| mentions(text, h));
    // `assertNever` has no `never`, so only the new code can tell.
    let imports = |f: &FileAnalysis| {
        let merged = f.src[MERGED];
        merged.contains("import")
            && merged.contains("default")
            && f.entities[y].iter().any(|e| {
                let text = f.src[y].get(e.span.clone()).unwrap_or("");
                text.contains("switch") && text.contains("default") && !f.src[BASE].contains(text)
            })
    };
    files
        .iter()
        .enumerate()
        .filter(|(_, f)| {
            let merged = f.src[MERGED];
            f.src[y] != f.src[BASE]
                && merged.contains("switch")
                && !merged.contains("@ts-nocheck")
                && mentions(merged, name)
                && (merged.contains("never") || calls(merged) || (outside && imports(f)))
        })
        .map(|(i, _)| i)
        .collect()
}

/// Whether version `y` removed or renamed code of the base that may check for a
/// `never` on the type `name`, or took a `switch`, a `never` or a `Record` out of
/// code it kept: a switch it adds may then be an old one that moved. Comments
/// don't count.
fn lost_code(files: &[&FileAnalysis], name: &str, y: usize) -> bool {
    files.iter().filter(|f| f.src[y] != f.src[BASE]).any(|f| {
        let kept: HashMap<(EntityKind, &str), &str> = f.entities[y]
            .iter()
            .map(|e| (e.key(), f.src[y].get(e.span.clone()).unwrap_or("")))
            .collect();
        f.entities[BASE].iter().any(|e| {
            let whole = f.src[BASE].get(e.span.clone()).unwrap_or("");
            let now = kept.get(&e.key()).copied();
            if now == Some(whole) {
                return false;
            }
            let text = without_comments(whole);
            // A type may name `name` or a `never` as it likes, but a namespace is
            // one too. A `Record` matters only if its keys may be of the type.
            let words: &[&str] = match e.kind {
                EntityKind::Type => &["switch"],
                _ if mentions(&text, name) => &["switch", "never", "Record"],
                _ => &["switch", "never"],
            };
            match e.kind {
                EntityKind::Import => false,
                // Its name says only where it stands.
                EntityKind::Interstitial => {
                    text.contains("switch") && !f.src[y].contains(whole.trim())
                }
                _ => match now.map(without_comments) {
                    Some(now) => words
                        .iter()
                        .any(|w| now.matches(w).count() < text.matches(w).count()),
                    None => {
                        words.iter().any(|w| text.contains(w))
                            || (e.kind != EntityKind::Type && mentions(&text, name))
                    }
                },
            }
        })
    })
}

/// `text` with a space for each comment. What only looks like the start of one,
/// in a string or a regex or after the `:` of a URL, stays.
fn without_comments(text: &str) -> Cow<'_, str> {
    if !text.contains("//") && !text.contains("/*") {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(['/', '"', '\'', '`', '\\']) {
        let (before, tail) = rest.split_at(at);
        out.push_str(before);
        let comment = if tail.starts_with("//") && !out.ends_with(':') {
            Some(tail.find('\n').unwrap_or(tail.len()))
        } else if tail.starts_with("/*") {
            tail.find("*/").filter(|end| *end > 1).map(|end| end + 2)
        } else {
            None
        };
        let end = match comment {
            Some(end) => {
                out.push(' ');
                end
            }
            None => {
                let end = quoted(tail).unwrap_or(1);
                out.push_str(tail.get(..end).unwrap_or(""));
                end
            }
        };
        rest = tail.get(end..).unwrap_or("");
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// The length of the string, template or escape that `text` starts with. `None`
/// when it starts with something else, or that doesn't end.
fn quoted(text: &str) -> Option<usize> {
    let mut chars = text.char_indices();
    let (_, quote) = chars.next()?;
    if quote == '\\' {
        return chars.next().map(|(i, c)| i + c.len_utf8());
    }
    if quote == '/' {
        return None;
    }
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '\n' if quote != '`' => return None,
            c if c == quote => return Some(i + c.len_utf8()),
            _ => {}
        }
    }
    None
}

/// The smallest entity of the merged `f` around `site`.
fn entity_around<'f>(f: &'f FileAnalysis, site: &Site) -> Option<&'f Entity> {
    let around = f.entities[MERGED]
        .iter()
        .filter(|e| e.span.contains(&site.at));
    around.min_by_key(|e| e.span.len())
}

/// Whether `site`, a switch of the merged `file`, can't be an old check in
/// another form: what the base and version `x` have by the name of the entity
/// around it, in any file, shows no sign of one ([`may_check`]). Other code
/// of that name that version `y` left as it was doesn't matter.
fn is_new(files: &[&FileAnalysis], file: usize, site: &Site, x: usize, y: usize) -> bool {
    let Some(home) = files.get(file) else {
        return false;
    };
    let Some(around) = entity_around(home, site) else {
        return false;
    };
    let now = without_comments(home.src[MERGED].get(around.span.clone()).unwrap_or(""));
    let name = strip_dup_suffix(&around.name);
    let unnamed = around.kind == EntityKind::Interstitial;
    !files.iter().enumerate().any(|(i, f)| {
        [BASE, x].into_iter().any(|v| {
            let mut old = f.entities[v].iter().filter(|e| match unnamed {
                // Its name says only where it stands.
                true => i == file && e.kind == EntityKind::Interstitial,
                false => strip_dup_suffix(&e.name) == name,
            });
            old.any(|e| {
                let text = f.src[v].get(e.span.clone()).unwrap_or("");
                let same = i == file && (unnamed || e.key() == around.key());
                (same || !f.src[y].contains(text.trim())) && may_check(text, &now, site)
            })
        })
    })
}

/// Whether `old`, an earlier form of the code `now` around `site`, may fail to
/// compile once the type of `site` has another member: it has a `switch`, a
/// `never` or a `Record`, or a line that `now` lacks uses the parameter or the
/// type. Reading a property of a literal or an enum member is no such use, and
/// neither is declaring the parameter.
fn may_check(old: &str, now: &str, site: &Site) -> bool {
    let old = without_comments(old);
    if ["switch", "never", "Never", "NEVER", "Record"]
        .iter()
        .any(|w| old.contains(w))
    {
        return true;
    }
    let kept: HashSet<&str> = now.lines().map(str::trim).collect();
    old.lines()
        .filter(|line| !kept.contains(line.trim()))
        .any(|line| {
            let mut declared = 0usize;
            for after in after_mentions(line, site.name) {
                let after = after.trim_start();
                let ty = after.strip_prefix(':').map(str::trim_start);
                if ty.is_some_and(|ty| ty.starts_with(site.ty)) {
                    declared += 1;
                } else if site.property.is_some() || !after.starts_with('.') {
                    return true;
                }
            }
            let types = after_mentions(line, site.ty).filter(|after| !after.starts_with('.'));
            types.count() > declared
        })
}

/// Whether version `y` may have taken `site`, a switch of the merged `file` on
/// the type `ty`, out of code that it kept and that now leads to the code around
/// the switch: code of the base that names the type, lost a line, and mentions
/// that code or something new that does. The line may have been a check in any
/// form, such as a table with a key for each member.
fn taken_out(files: &[&FileAnalysis], file: usize, site: &Site, ty: &str, y: usize) -> bool {
    let Some((home, around)) = files
        .get(file)
        .and_then(|f| Some((f, entity_around(f, site)?)))
    else {
        return true;
    };
    let names = names_leading_to(files, home, around, y);
    let owner = around.name.rsplit_once('.').map(|(owner, _)| owner);
    files.iter().filter(|f| f.src[y] != f.src[BASE]).any(|f| {
        let same_file = f.path == home.path;
        let kept: HashMap<(EntityKind, &str), &str> = f.entities[y]
            .iter()
            .map(|e| (e.key(), f.src[y].get(e.span.clone()).unwrap_or("")))
            .collect();
        let mut types = BTreeSet::from([ty, site.ty]);
        types.extend(aliases(f.src[BASE], ty));
        f.entities[BASE].iter().any(|e| {
            let is_owner = e.kind == EntityKind::Class && owner == Some(e.name.as_str());
            if matches!(e.kind, EntityKind::Import | EntityKind::Type)
                || (same_file && (e.key() == around.key() || is_owner))
            {
                return false;
            }
            let old = f.src[BASE].get(e.span.clone()).unwrap_or("");
            let now = match e.kind {
                // Its name says only where it stands.
                EntityKind::Interstitial => Some(f.src[y]),
                _ => kept.get(&e.key()).copied(),
            };
            if now == Some(old) {
                return false;
            }
            let old = without_comments(old);
            if !types.iter().any(|ty| mentions(&old, ty)) {
                return false;
            }
            // `lost_code` knows the type by its own name only.
            let Some(now) = now.map(without_comments) else {
                return true;
            };
            let lines: HashSet<&str> = now.lines().map(str::trim).collect();
            let mut before = old.lines().map(str::trim);
            before.any(|line| !line.is_empty() && !lines.contains(line))
                && names.iter().any(|name| mentions(&now, name))
        })
    })
}

/// The names in version `y` that lead to the entity `around` of `home`: its own
/// and its class's, what an import or an export calls them, and those of new
/// code that mentions one.
fn names_leading_to<'f>(
    files: &[&'f FileAnalysis],
    home: &'f FileAnalysis,
    around: &'f Entity,
    y: usize,
) -> BTreeSet<&'f str> {
    let mut names = BTreeSet::new();
    if around.kind != EntityKind::Interstitial {
        names.extend(name_parts(&around.name));
    }
    if home.src[y].contains("export default") {
        for f in files {
            names.extend(default_imports(f.src[y], |source| {
                resolves_to(f.path, source, home.path) == Some(true)
            }));
        }
    }
    let mut new = Vec::new();
    for f in files.iter().filter(|f| f.src[y] != f.src[BASE]) {
        let before: HashSet<(EntityKind, &str)> =
            f.entities[BASE].iter().map(Entity::key).collect();
        for e in f.entities[y].iter() {
            if !matches!(e.kind, EntityKind::Import | EntityKind::Interstitial)
                && !before.contains(&e.key())
            {
                let text = f.src[y].get(e.span.clone()).unwrap_or("");
                new.push((e.name.as_str(), without_comments(text)));
            }
        }
    }
    loop {
        let known = names.len();
        let mut more = Vec::new();
        for name in &names {
            for f in files {
                more.extend(aliases(f.src[y], name));
            }
            for (user, text) in &new {
                if mentions(text, name) {
                    more.extend(name_parts(user));
                }
            }
        }
        names.extend(more);
        if names.len() == known {
            return names;
        }
    }
}

/// The names that other code may use for the entity `name`: `T` and `m` for the
/// method `T.m`.
fn name_parts(name: &str) -> impl Iterator<Item = &str> {
    let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '#');
    strip_dup_suffix(name)
        .split(move |c| !word(c))
        .map(|part| part.trim_start_matches('#'))
        .filter(|part| !matches!(*part, "" | "get" | "set" | "default" | "constructor"))
}

/// The name that `text` starts with, or nothing.
fn leading_name(text: &str) -> &str {
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let end = text.find(|c| !word(c)).unwrap_or(text.len());
    text.get(..end).unwrap_or("")
}

/// Each `k` of an `h as k` in `text`, for the `name` `h`.
fn aliases<'t>(text: &'t str, name: &'t str) -> Vec<&'t str> {
    let mut out = Vec::new();
    for after in after_mentions(text, name) {
        let after = after.trim_start().strip_prefix("as");
        let Some(alias) = after.filter(|after| after.starts_with(char::is_whitespace)) else {
            continue;
        };
        out.push(leading_name(alias.trim_start()));
    }
    out.retain(|alias| !matches!(*alias, "" | "default"));
    out
}

/// The local names of the default imports in `text` whose module is `home`.
fn default_imports(text: &str, home: impl Fn(&str) -> bool) -> Vec<&str> {
    let mut out = Vec::new();
    for after in after_mentions(text, "import") {
        let clause = after.split(';').next().unwrap_or("");
        let source = clause
            .split_once("from")
            .and_then(|(_, rest)| rest.trim_start().split(['"', '\'']).nth(1));
        if !source.is_some_and(&home) {
            continue;
        }
        let name = leading_name(clause.trim_start());
        if !matches!(name, "" | "type") {
            out.push(name);
        }
        out.extend(aliases(clause, "default"));
    }
    out
}

/// What follows each mention of `name` in `text` as a whole word.
fn after_mentions<'t>(text: &'t str, name: &'t str) -> impl Iterator<Item = &'t str> {
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    text.match_indices(name).filter_map(move |(i, _)| {
        let after = text.get(i + name.len()..)?;
        let inside = text.get(..i)?.ends_with(word) || after.starts_with(word);
        (!inside).then_some(after)
    })
}

/// Whether `text` seems to declare `name` with `keyword`.
fn declares(text: &str, keyword: &str, name: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    text.split(keyword).skip(1).any(|rest| {
        rest.starts_with(char::is_whitespace)
            && rest
                .trim_start()
                .strip_prefix(name)
                .is_some_and(|after| !after.starts_with(word))
    })
}

/// Whether a file of the merge has a `declare module` or the like and names
/// `name`, so that it may add to the type or function.
fn augmented(files: &[&FileAnalysis], opaque: &[&str], name: &str) -> bool {
    let augments = |text: &str| {
        mentions(text, name)
            && text.split("declare").skip(1).any(|rest| {
                let rest = rest.trim_start();
                ["module", "global", "namespace"]
                    .iter()
                    .any(|w| rest.starts_with(w))
            })
    };
    let all = files.iter().flat_map(|f| f.src);
    all.chain(opaque.iter().copied()).any(augments)
}

/// Whether another file may add to the type or function `name` of file `home`:
/// one that [`augmented`] finds, or, when `home` seems to be a script (whose
/// declarations are global), any that declares the name too.
fn declared_elsewhere(files: &[&FileAnalysis], opaque: &[&str], home: usize, name: &str) -> bool {
    if augmented(files, opaque, name) {
        return true;
    }
    let module = |f: &&FileAnalysis| {
        let mut lines = f.src[MERGED].lines().map(str::trim_start);
        lines.any(|l| l.starts_with("import") || l.starts_with("export"))
    };
    if files.get(home).is_some_and(module) {
        return false;
    }
    let others = files.iter().enumerate().filter(|(i, _)| *i != home);
    others
        .map(|(_, f)| f.src[MERGED])
        .chain(opaque.iter().copied())
        .any(|text| {
            let keywords = ["enum", "type", "function"];
            keywords.iter().any(|k| declares(text, k, name))
        })
}

/// A member of a type, or what a `case` compares with. A number and a string of
/// its digits differ.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Key<'s> {
    /// `E.A` or `E["A"]`, with `E` the type.
    Member(&'s str),
    Str(&'s str),
    Num(i64),
}

/// The members of a type, or the values of one property of its members.
#[derive(Clone)]
struct Members<'s> {
    is_enum: bool,
    /// Each member as a `case` names it, with its value. For a union they are
    /// the same.
    list: Vec<(Key<'s>, Key<'s>)>,
}

impl<'s> Members<'s> {
    fn has(&self, name: &Key) -> bool {
        self.list.iter().any(|(known, _)| known == name)
    }

    /// The members that a switch with `cases` lacks. `None` when a case is none
    /// of this type.
    fn missing(&self, cases: &BTreeSet<Key<'s>>) -> Option<Vec<Key<'s>>> {
        // Two enum members with one value are one type.
        let mut set = BTreeSet::new();
        for case in cases {
            let (_, value) = self.list.iter().find(|(name, _)| name == case)?;
            set.insert(*value);
        }
        let lacks = self.list.iter().filter(|(_, value)| !set.contains(value));
        Some(lacks.map(|(name, _)| *name).collect())
    }
}

/// The function a call names, and the index of the argument in question.
type Helper<'s> = (&'s str, usize);

/// A `switch` on a parameter, or a property of one, with a `never` check on the
/// parameter, all of its cases readable.
struct Site<'s> {
    /// The start of the `switch`.
    at: usize,
    /// The parameter.
    name: &'s str,
    /// The local name of the parameter's type.
    ty: &'s str,
    /// The property of the parameter that is the subject, if it is one.
    property: Option<&'s str>,
    cases: BTreeSet<Key<'s>>,
    /// The function that `default` passes the subject to: it is a `never` check
    /// only if the parameter there is a `never`. `None` for a variable.
    helper: Option<Helper<'s>>,
    /// The line of the `never` check, from 1.
    line: usize,
    /// A comment turns off type errors there.
    silenced: bool,
}

/// A top-level enum or type alias.
struct TypeDecl<'s> {
    /// Exported by its own statement.
    exported: bool,
    /// `None`: not an enum or a union of literals that this check can read.
    members: Option<Members<'s>>,
    /// For a union of object types only, the properties of each that have one
    /// literal as their type.
    objects: Option<Vec<HashMap<&'s str, Key<'s>>>>,
}

impl<'s> TypeDecl<'s> {
    /// What a `switch` on a value of this type, or on its `property`, tells
    /// apart. `None` when that is unknown, or narrows nothing.
    fn members(&self, property: Option<&str>) -> Option<Members<'s>> {
        let Some(property) = property else {
            return self.members.clone();
        };
        let mut list = Vec::new();
        for object in self.objects.as_ref()? {
            let value = *object.get(property)?;
            if !list.contains(&(value, value)) {
                list.push((value, value));
            }
        }
        (list.len() > 1).then_some(Members {
            is_enum: false,
            list,
        })
    }
}

/// A top-level function with only plain names as parameters.
struct Function {
    /// Exported by its own statement, by its name.
    exported: bool,
    /// Whether each parameter is required and written `never`.
    never: Vec<bool>,
}

/// What this check needs from one version of a file. It borrows only the
/// source text, so that one syntax tree at a time is held.
#[derive(Default)]
struct Module<'s> {
    /// How often each name is bound anywhere in the file.
    bound: HashMap<&'s str, usize>,
    types: HashMap<&'s str, TypeDecl<'s>>,
    functions: HashMap<&'s str, Function>,
    /// The module and the name there of each named import, by local name.
    imports: HashMap<&'s str, (&'s str, &'s str)>,
    sites: Vec<Site<'s>>,
}

impl<'s> Module<'s> {
    fn new(tree: &Tree, src: &'s str) -> Self {
        let mut out = Module::default();
        // Where each name was last mentioned. The walk is in source order, and
        // sees a switch before its operands.
        let mut seen: HashMap<&'s str, usize> = HashMap::new();
        walk(tree, |node| {
            for name in bound_names(node, src) {
                *out.bound.entry(name).or_default() += 1;
                // For a class, whose name is no `identifier`.
                seen.insert(name, node.start_byte());
            }
            match node.kind() {
                "enum_declaration" | "type_alias_declaration" => out.add_type(node, src),
                "function_declaration" => out.add_function(node, src),
                "import_specifier" => out.add_import(node, src),
                "identifier"
                | "shorthand_property_identifier"
                | "shorthand_property_identifier_pattern" => {
                    if let Some(name) = src.get(node.byte_range()) {
                        seen.insert(name, node.start_byte());
                    }
                }
                "switch_statement" => out.sites.extend(site(node, &seen, src)),
                _ => {}
            }
        });
        out
    }

    fn add_type(&mut self, node: Node, src: &'s str) {
        let Some((name, exported)) = top_level(node, src) else {
            return;
        };
        let (members, objects) = match node.kind() {
            "enum_declaration" => (enum_members(node, src), None),
            _ => (union_members(node, src), union_objects(node, src)),
        };
        let decl = TypeDecl {
            exported,
            members,
            objects,
        };
        self.types.insert(name, decl);
    }

    fn add_function(&mut self, node: Node, src: &'s str) {
        let Some((name, exported)) = top_level(node, src) else {
            return;
        };
        if let Some(never) = never_parameters(node, src) {
            self.functions.insert(name, Function { exported, never });
        }
    }

    fn add_import(&mut self, spec: Node, src: &'s str) {
        let mut statement = spec;
        while statement.kind() != "import_statement" {
            let Some(parent) = statement.parent() else {
                return;
            };
            statement = parent;
        }
        let source = statement
            .child_by_field_name("source")
            .and_then(|s| plain_string(s, src));
        if let (Some(name), Some(source)) = (node_field(spec, "name", src), source) {
            let local = node_field(spec, "alias", src).unwrap_or(name);
            self.imports.insert(local, (source, name));
        }
    }

    fn times_bound(&self, name: &str) -> usize {
        self.bound.get(name).copied().unwrap_or(0)
    }
}

/// The name of the declaration `node` and whether its own statement exports it.
/// `None` when it is not at the top level of the file, or a default export.
fn top_level<'s>(node: Node, src: &'s str) -> Option<(&'s str, bool)> {
    let mut parent = node.parent()?;
    let exported = parent.kind() == "export_statement";
    if exported {
        let mut cursor = parent.walk();
        if parent.children(&mut cursor).any(|n| n.kind() == "default") {
            return None;
        }
        parent = parent.parent()?;
    }
    let name = node_field(node, "name", src)?;
    (parent.kind() == "program").then_some((name, exported))
}

/// Whether each parameter of `function` is required and written `never`. `None`
/// for a generic function, or one with a parameter that is no plain name: a
/// `this` takes no argument and a rest parameter takes many.
fn never_parameters(function: Node, src: &str) -> Option<Vec<bool>> {
    if function.child_by_field_name("type_parameters").is_some() {
        return None;
    }
    let mut out = Vec::new();
    for parameter in children(function.child_by_field_name("parameters")?) {
        identifier(parameter.child_by_field_name("pattern")?, src)?;
        let ty = annotated_type(parameter).and_then(|ty| src.get(ty.byte_range()));
        let required = parameter.kind() == "required_parameter"
            && parameter.child_by_field_name("value").is_none();
        out.push(required && ty == Some("never"));
    }
    Some(out)
}

/// The named children of `node` that are no comments.
fn children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|n| !is_comment(*n))
        .collect()
}

fn is_comment(node: Node) -> bool {
    matches!(node.kind(), "comment" | "html_comment")
}

/// The names `node` itself binds, as a value or a type. Too many only make a
/// name unknown.
fn bound_names<'s>(node: Node, src: &'s str) -> Vec<&'s str> {
    let field = |name: &str| node.child_by_field_name(name).into_iter().collect();
    let mut stack: Vec<Node> = match node.kind() {
        "class"
        | "class_declaration"
        | "abstract_class_declaration"
        | "interface_declaration"
        | "enum_declaration"
        | "type_alias_declaration"
        | "function_declaration"
        | "function_expression"
        | "function_signature"
        | "generator_function"
        | "generator_function_declaration"
        | "internal_module"
        | "module"
        | "type_parameter"
        | "mapped_type_clause"
        | "variable_declarator" => field("name"),
        "required_parameter" | "optional_parameter" => field("pattern"),
        "arrow_function" | "catch_clause" => field("parameter"),
        "for_in_statement" => field("left"),
        "import_specifier" => match node.child_by_field_name("alias") {
            Some(alias) => vec![alias],
            None => field("name"),
        },
        "infer_type"
        | "import_clause"
        | "namespace_import"
        | "import_require_clause"
        | "import_alias" => children(node).into_iter().take(1).collect(),
        _ => return Vec::new(),
    };
    let mut out = Vec::new();
    while let Some(node) = stack.pop() {
        match node.kind() {
            "identifier" | "type_identifier" | "shorthand_property_identifier_pattern" => {
                out.extend(src.get(node.byte_range()));
            }
            "assignment_pattern" | "object_assignment_pattern" => {
                stack.extend(node.child_by_field_name("left"));
            }
            "pair_pattern" => stack.extend(node.child_by_field_name("value")),
            "array_pattern" | "object_pattern" | "rest_pattern" => stack.extend(children(node)),
            _ => {}
        }
    }
    out
}

/// The value of a decimal integer as JavaScript prints it: `010` is octal.
fn integer(node: Node, src: &str) -> Option<i64> {
    if node.kind() != "number" {
        return None;
    }
    let text = src.get(node.byte_range())?;
    let number: i64 = text.parse().ok()?;
    (number <= MAX_SAFE_INTEGER && number.to_string() == text).then_some(number)
}

/// A plain string or a decimal integer.
fn plain_literal<'s>(node: Node, src: &'s str) -> Option<Key<'s>> {
    match node.kind() {
        "number" => integer(node, src).map(Key::Num),
        _ => plain_string(node, src).map(Key::Str),
    }
}

/// The members of an enum with their values: `None` when one is unknown.
fn enum_members<'s>(node: Node, src: &'s str) -> Option<Members<'s>> {
    let mut list = Vec::new();
    let mut names = HashSet::new();
    // The value of a next member without one.
    let mut next = Some(0i64);
    for member in children(node.child_by_field_name("body")?) {
        let assigned = member.kind() == "enum_assignment";
        let name = match assigned {
            true => member.child_by_field_name("name")?,
            false => member,
        };
        let name = enum_member_name(name, src).filter(|n| !n.contains('\\'))?;
        let value = match assigned {
            true => plain_literal(member.child_by_field_name("value")?, src)?,
            false => Key::Num(next?),
        };
        next = match value {
            Key::Num(n) => n.checked_add(1).filter(|n| *n <= MAX_SAFE_INTEGER),
            _ => None,
        };
        if !names.insert(name) {
            return None;
        }
        list.push((Key::Member(name), value));
    }
    Some(Members {
        is_enum: true,
        list,
    })
}

/// The members of a type alias for a union of plain strings and integers.
fn union_members<'s>(node: Node, src: &'s str) -> Option<Members<'s>> {
    if node.child_by_field_name("type_parameters").is_some() {
        return None;
    }
    let mut list = Vec::new();
    let mut known = HashSet::new();
    let mut stack = vec![node.child_by_field_name("value")?];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "union_type" => stack.extend(children(node).into_iter().rev()),
            "literal_type" => {
                let member = plain_literal(*children(node).first()?, src)?;
                if known.insert(member) {
                    list.push((member, member));
                }
            }
            _ => return None,
        }
    }
    Some(Members {
        is_enum: false,
        list,
    })
}

/// The properties of each member of a type alias for a union of object types.
fn union_objects<'s>(node: Node, src: &'s str) -> Option<Vec<HashMap<&'s str, Key<'s>>>> {
    if node.child_by_field_name("type_parameters").is_some() {
        return None;
    }
    let mut out = Vec::new();
    let mut stack = vec![node.child_by_field_name("value")?];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "union_type" => stack.extend(children(node).into_iter().rev()),
            "object_type" => out.push(literal_properties(node, src)?),
            _ => return None,
        }
    }
    Some(out)
}

/// The required properties of an object type that have one plain literal as
/// their type. `None` when it has a member without a plain name.
fn literal_properties<'s>(object: Node, src: &'s str) -> Option<HashMap<&'s str, Key<'s>>> {
    let mut all: HashMap<&'s str, Option<Key<'s>>> = HashMap::new();
    for member in children(object) {
        if !matches!(member.kind(), "property_signature" | "method_signature") {
            return None;
        }
        let name = member.child_by_field_name("name")?;
        let name = match name.kind() {
            "property_identifier" => src
                .get(name.byte_range())
                .filter(|text| !text.contains('\\'))?,
            _ => plain_string(name, src)?,
        };
        let mut cursor = member.walk();
        let optional = member.children(&mut cursor).any(|n| n.kind() == "?");
        let literal = annotated_type(member)
            .filter(|ty| ty.kind() == "literal_type" && !optional)
            .and_then(|ty| plain_literal(*children(ty).first()?, src));
        // One that is declared twice has no known type.
        all.entry(name)
            .and_modify(|value| *value = None)
            .or_insert(literal);
    }
    let known = all.into_iter();
    Some(known.filter_map(|(k, v)| Some((k, v?))).collect())
}

/// What this check needs of the `switch` statement `node`, when it is one that
/// the module docs describe. `seen` has the start of the last mention of each
/// name before `node`.
fn site<'s>(node: Node, seen: &HashMap<&'s str, usize>, src: &'s str) -> Option<Site<'s>> {
    let mut subject = node.child_by_field_name("value")?;
    while subject.kind() == "parenthesized_expression" {
        let inner = children(subject);
        let [only] = inner.as_slice() else {
            return None;
        };
        subject = *only;
    }
    let mut property = None;
    if subject.kind() == "member_expression" {
        let name = subject.child_by_field_name("property")?;
        if name.kind() != "property_identifier"
            || subject.child_by_field_name("optional_chain").is_some()
        {
            return None;
        }
        let text = src.get(name.byte_range())?;
        property = Some(text).filter(|text| !text.contains('\\'));
        property?;
        subject = subject.child_by_field_name("object")?;
    }
    let name = identifier(subject, src)?;
    let (function, parameter) = parameter_of(node, name, src)?;
    let declared = parameter.child_by_field_name("pattern")?.start_byte();
    if parameter.kind() != "required_parameter"
        || parameter.child_by_field_name("value").is_some()
        || seen.get(name) != Some(&declared)
    {
        return None;
    }
    let ty = annotated_type(parameter)?;
    if ty.kind() != "type_identifier" {
        return None;
    }
    let ty = src.get(ty.byte_range())?;

    let mut cases = BTreeSet::new();
    let mut check = None;
    let mut before: Option<Node> = None;
    for clause in children(node.child_by_field_name("body")?) {
        match clause.kind() {
            "switch_case" => {
                let value = clause.child_by_field_name("value")?;
                cases.insert(match property {
                    Some(_) => plain_literal(value, src)?,
                    None => case_key(value, ty, src)?,
                });
            }
            "switch_default" if check.is_none() => {
                if before.is_some_and(|clause| !jumps_at_end(clause)) {
                    return None;
                }
                check = Some(never_check(clause, name, src)?);
            }
            _ => return None,
        }
        before = Some(clause);
    }
    let (check, helper) = check?;
    // Last: these read the most.
    if after_jump(node, function) || !never_rebound(function, name, src) {
        return None;
    }
    Some(Site {
        at: node.start_byte(),
        name,
        ty,
        property,
        cases,
        helper,
        line: check.start_position().row.checked_add(1)?,
        silenced: silenced(check, src) || silenced_above(check, src),
    })
}

fn identifier<'s>(node: Node, src: &'s str) -> Option<&'s str> {
    (node.kind() == "identifier").then(|| src.get(node.byte_range()))?
}

/// The type in the annotation of a parameter or variable.
fn annotated_type(node: Node) -> Option<Node> {
    let annotation = node.child_by_field_name("type")?;
    (annotation.kind() == "type_annotation").then(|| children(annotation).first().copied())?
}

/// The nearest function around `node` that has a parameter `name`, and that
/// parameter. `None` for a `node` in the increment of a `for`, which runs after
/// the loop's body.
fn parameter_of<'t>(node: Node<'t>, name: &str, src: &str) -> Option<(Node<'t>, Node<'t>)> {
    let mut child = node;
    while let Some(parent) = child.parent() {
        let is = |field: &str| parent.child_by_field_name(field) == Some(child);
        if parent.kind() == "for_statement" && is("increment") {
            return None;
        }
        if let Some(list) = parent.child_by_field_name("parameters") {
            let found = children(list).into_iter().find(|parameter| {
                let pattern = parameter.child_by_field_name("pattern");
                pattern.and_then(|p| identifier(p, src)) == Some(name)
            });
            if let Some(parameter) = found.filter(|_| is("body")) {
                return Some((parent, parameter));
            }
        }
        child = parent;
    }
    None
}

/// What a `case` of a switch on the type `ty` compares with: `None` when it
/// can't be read.
fn case_key<'s>(value: Node, ty: &str, src: &'s str) -> Option<Key<'s>> {
    let member = match value.kind() {
        "member_expression" => {
            let property = value.child_by_field_name("property")?;
            src.get(property.byte_range())
                .filter(|text| !text.contains('\\'))?
        }
        "subscript_expression" => plain_string(value.child_by_field_name("index")?, src)?,
        _ => return plain_literal(value, src),
    };
    let object = identifier(value.child_by_field_name("object")?, src)?;
    (object == ty).then_some(Key::Member(member))
}

/// The statement of `default`, in a block or not, that checks that `name` is a
/// `never`: a `const x: never = name` or a `name satisfies never` that it starts
/// with, or a call that it holds alone, with what that calls.
fn never_check<'t, 's>(
    default: Node<'t>,
    name: &str,
    src: &'s str,
) -> Option<(Node<'t>, Option<Helper<'s>>)> {
    let mut statements = children(default);
    let mut first = *statements.first()?;
    let mut alone = statements.len() == 1;
    if first.kind() == "statement_block" {
        statements = children(first);
        first = *statements.first()?;
        alone &= statements.len() == 1;
    }
    if first.kind() != "lexical_declaration" {
        if satisfies_never(first, name, src) {
            return Some((first, None));
        }
        let helper = passed_to(first, name, src).filter(|_| alone)?;
        return Some((first, Some(helper)));
    }
    let declarators = children(first);
    let [declarator] = declarators.as_slice() else {
        return None;
    };
    let ty = annotated_type(*declarator)?;
    let value = identifier(declarator.child_by_field_name("value")?, src)?;
    (src.get(ty.byte_range()) == Some("never") && value == name).then_some((first, None))
}

/// The expression that `statement` is, returns or throws.
fn only_expression(statement: Node) -> Option<Node> {
    if !matches!(
        statement.kind(),
        "expression_statement" | "return_statement" | "throw_statement"
    ) {
        return None;
    }
    let inner = children(statement);
    (inner.len() == 1).then(|| inner.first().copied())?
}

/// Whether `statement` is, returns or throws exactly `name satisfies never`.
fn satisfies_never(statement: Node, name: &str, src: &str) -> bool {
    let Some(check) = only_expression(statement).filter(|n| n.kind() == "satisfies_expression")
    else {
        return false;
    };
    matches!(children(check).as_slice(), [value, ty]
        if identifier(*value, src) == Some(name) && src.get(ty.byte_range()) == Some("never"))
}

/// The function that `statement`, a call or the `return` or `throw` of one,
/// passes `name` to, once and as it is. `None` when an argument before it may
/// do more than read a value, or the index is unsure.
fn passed_to<'s>(statement: Node, name: &str, src: &'s str) -> Option<Helper<'s>> {
    let call = only_expression(statement)?;
    if call.kind() != "call_expression" || call.child_by_field_name("type_arguments").is_some() {
        return None;
    }
    let function = identifier(call.child_by_field_name("function")?, src)?;
    // Else a template string.
    let list = call
        .child_by_field_name("arguments")
        .filter(|list| list.kind() == "arguments")?;
    let mut index = None;
    for (i, argument) in children(list).into_iter().enumerate() {
        if argument.kind() == "spread_element" {
            return None;
        }
        let read = identifier(argument, src);
        if read == Some(name) {
            if index.replace(i).is_some() {
                return None;
            }
        } else if index.is_none() && read.is_none() && plain_literal(argument, src).is_none() {
            return None;
        }
    }
    Some((function, index?))
}

fn is_jump(node: Node) -> bool {
    matches!(
        node.kind(),
        "return_statement" | "throw_statement" | "break_statement" | "continue_statement"
    )
}

/// Whether the last statement of `clause`, or of a block that is its last
/// statement, is a jump.
fn jumps_at_end(clause: Node) -> bool {
    let last = |node: Node| children(node).last().is_some_and(|n| is_jump(*n));
    let end = children(clause).pop();
    end.is_some_and(|end| is_jump(end) || (end.kind() == "statement_block" && last(end)))
}

/// Whether `node` is a loop whose condition is `true` or left out. A `break` may
/// still end it, which is not looked for.
fn is_endless(node: Node) -> bool {
    if !matches!(
        node.kind(),
        "while_statement" | "do_statement" | "for_statement"
    ) {
        return false;
    }
    let Some(mut condition) = node.child_by_field_name("condition") else {
        return true;
    };
    while matches!(
        condition.kind(),
        "parenthesized_expression" | "expression_statement"
    ) {
        let Some(inner) = children(condition).pop() else {
            return true;
        };
        condition = inner;
    }
    matches!(condition.kind(), "true" | "empty_statement")
}

/// Whether a jump or an endless loop stands before `node` in its block, or
/// before a block around it, up to `function`: code after one is never reached.
fn after_jump(node: Node, function: Node) -> bool {
    let mut child = node;
    while let Some(parent) = child.parent().filter(|_| child != function) {
        if matches!(
            parent.kind(),
            "statement_block" | "switch_case" | "switch_default"
        ) {
            let mut before = children(parent).into_iter();
            let start = child.start_byte();
            if before.any(|n| n.start_byte() < start && (is_jump(n) || is_endless(n))) {
                return true;
            }
        }
        child = parent;
    }
    false
}

/// Whether `function` binds `name` exactly once, in any scope, and never assigns
/// to it or to anything in it.
fn never_rebound(function: Node, name: &str, src: &str) -> bool {
    let mut times = 0usize;
    let mut stack = vec![function];
    while let Some(node) = stack.pop() {
        times += bound_names(node, src)
            .iter()
            .filter(|n| **n == name)
            .count();
        let target = match node.kind() {
            "assignment_expression" | "augmented_assignment_expression" | "for_in_statement" => {
                node.child_by_field_name("left")
            }
            "update_expression" => node.child_by_field_name("argument"),
            _ => None,
        };
        if times > 1 || target.is_some_and(|target| assigns(target, name, src)) {
            return false;
        }
        stack.extend(children(node));
    }
    times == 1
}

/// Whether an assignment to `target` changes `name` or something in it. A
/// mention in a pattern counts too.
fn assigns(target: Node, name: &str, src: &str) -> bool {
    let mut stack = vec![target];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "identifier" | "shorthand_property_identifier_pattern" => {
                if src.get(node.byte_range()) == Some(name) {
                    return true;
                }
            }
            "member_expression" | "subscript_expression" => {
                stack.extend(node.child_by_field_name("object"));
            }
            _ => stack.extend(children(node)),
        }
    }
    false
}

/// Whether a comment on the lines right above `site` turns off type errors on
/// its line, whatever else that line starts with.
fn silenced_above(site: Node, src: &str) -> bool {
    let before = src.get(..site.start_byte()).unwrap_or("");
    before
        .rsplit('\n')
        .skip(1)
        .map(str::trim)
        .take_while(|line| line.is_empty() || line.starts_with("//") || line.starts_with("/*"))
        .any(turns_off)
}

/// Whether `text` has a comment that turns off type errors.
fn turns_off(text: &str) -> bool {
    text.contains("@ts-ignore") || text.contains("@ts-expect-error")
}

/// Whether type errors at `site` are turned off, by a comment in its statement
/// or right above it, or `site` is in a namespace or a `declare`.
fn silenced(site: Node, src: &str) -> bool {
    let mut statement = None;
    let mut node = site;
    while let Some(parent) = node.parent() {
        match parent.kind() {
            "internal_module" | "module" | "ambient_declaration" => return true,
            "program" | "statement_block" | "class_body" => {
                statement.get_or_insert(node);
            }
            _ => {}
        }
        node = parent;
    }
    let Some(statement) = statement else {
        return true;
    };
    let mut first = statement;
    while let Some(comment) = first.prev_sibling().filter(|n| is_comment(*n)) {
        first = comment;
    }
    src.get(first.start_byte()..statement.end_byte())
        .map_or(true, turns_off)
}

/// The exported functions of an unchanged file, by name.
type Functions = Rc<HashMap<String, Function>>;

/// The directory of the repository-relative `path`: `""` is the root.
fn directory(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

/// The directories whose files the relative import `source` in the file at
/// `importer` can name: that of the target, and the target as a directory.
/// `None` for one above the repository's root.
fn directories(importer: &str, source: &str) -> Option<Vec<String>> {
    let mut parts: Vec<&str> = directory(importer)
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    for part in source.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    let target = parts.join("/");
    let mut out = Vec::new();
    // Else the source names a directory, never a file.
    if !matches!(source.rsplit('/').next(), Some("" | "." | "..")) {
        out.push(directory(&target).to_string());
    }
    out.push(target);
    Some(out)
}

/// Whether the relative import `source` in the file at `importer` can name the
/// file at `path`, which may be a declaration file (`n.d.ts` for `./n`). `None`
/// for a package or a path alias.
fn can_name(importer: Option<&str>, source: &str, path: &str) -> Option<bool> {
    let code = [".d.ts", ".d.mts", ".d.cts"]
        .iter()
        .find_map(|end| path.strip_suffix(end))
        .map(|stem| format!("{stem}.ts"));
    resolves_to(importer, source, Some(code.as_deref().unwrap_or(path)))
}

/// The only unchanged file that the relative import `source` in the file at
/// `importer` can name. `listed` has the files of each directory asked for.
/// `None` when that is unsure.
fn outside_file(
    importer: &str,
    source: &str,
    repo: &dyn RepoFiles,
    listed: &mut HashMap<String, Option<Vec<String>>>,
) -> Option<String> {
    let mut found = BTreeSet::new();
    let mut packages = Vec::new();
    for dir in directories(importer, source)? {
        let files = listed
            .entry(dir)
            .or_insert_with_key(|dir| repo.files_in(dir))
            .as_ref()?;
        for path in files {
            if can_name(Some(importer), source, path) == Some(true) {
                found.insert(path.clone());
            } else if path.rsplit('/').next() == Some("package.json") {
                packages.push(directory(path).to_string());
            }
        }
    }
    let mut found = found.into_iter();
    let path = found.next().filter(|_| found.next().is_none())?;
    // An `index` file, where a `package.json` may name another one.
    let is_index = path
        .rsplit('/')
        .next()
        .is_some_and(|file| file.starts_with("index."));
    if is_index && packages.iter().any(|dir| is_in_dir(&path, dir)) {
        return None;
    }
    Some(path)
}

/// The functions that the unchanged file at `path` exports by their names,
/// each bound once there. `None` when it can't be read.
fn exported_functions(path: &str, src: &str) -> Option<Functions> {
    let lang = Language::from_path(Path::new(path))
        .filter(|lang| matches!(*lang, Language::TypeScript | Language::Tsx))?;
    if src.len() > MAX_FILE_BYTES {
        return None;
    }
    let tree = parse_with_tree(lang, src).ok()?.tree;
    if tree.root_node().has_error() {
        return None;
    }
    let mut module = Module::new(&tree, src);
    let functions = std::mem::take(&mut module.functions);
    Some(Rc::new(
        functions
            .into_iter()
            .filter(|(name, f)| f.exported && module.times_bound(name) == 1)
            .map(|(name, f)| (name.to_string(), f))
            .collect(),
    ))
}

/// The files of the merge, and what was read from those that matter.
struct World<'f, 's> {
    files: &'f [&'f FileAnalysis<'s>],
    /// The merged text of the files no entities were read from.
    opaque: &'f [&'f str],
    /// Each file's versions. `None`: one of them is unknown.
    modules: HashMap<usize, Option<[Module<'s>; 4]>>,
    /// The functions of the unchanged file that an import names, by the file of
    /// the import and its source. They are the same in every version.
    outside: HashMap<(usize, &'s str), Functions>,
}

/// What the type of a [`Candidate`] has in each version, by the property that a
/// `switch` is on, if any.
type Tables<'s> = HashMap<Option<&'s str>, [Option<Members<'s>>; 4]>;

/// Whether version `x` alone added `key` to what a `switch` on `property` tells
/// apart, version `y` did not, and all versions are known.
fn added(tables: &Tables, property: Option<&str>, key: &Key, x: usize, y: usize) -> bool {
    let Some(versions) = tables.get(&property) else {
        return false;
    };
    let [Some(base), Some(with), Some(without), Some(merged)] =
        [BASE, x, y, MERGED].map(|v| versions.get(v).and_then(Option::as_ref))
    else {
        return false;
    };
    [base, with, without]
        .iter()
        .all(|m| m.is_enum == merged.is_enum)
        && merged.has(key)
        && with.has(key)
        && !base.has(key)
        && !without.has(key)
}

/// A switch of one version on the type of a [`Candidate`].
struct Resolved<'m, 's> {
    site: &'m Site<'s>,
    missing: Vec<Key<'s>>,
    /// Its `default` is known to be a `never` check in this version.
    checked: bool,
}

impl<'s> World<'_, 's> {
    /// Read every version of `file`, once. What is skipped can't depend on why
    /// the file is read: a user of one type may hold the function of another.
    fn read(&mut self, file: usize, home: bool) {
        if self.modules.contains_key(&file) {
            return;
        }
        let read = |f: &FileAnalysis<'s>, v: usize| {
            let src = f.src[v];
            // Also a version without the file.
            let calls = src.contains("switch") && src.contains("default");
            if !home && !src.contains("never") && !calls {
                return Some(Module::default());
            }
            if !f.tree_ok(v) {
                return None;
            }
            Some(Module::new(&*f.tree(v)?, src))
        };
        let modules = self.files.get(file).and_then(|f| {
            Some([
                read(f, BASE)?,
                read(f, OURS)?,
                read(f, THEIRS)?,
                read(f, MERGED)?,
            ])
        });
        self.modules.insert(file, modules);
    }

    fn module(&self, file: usize, v: usize) -> Option<&Module<'s>> {
        self.modules.get(&file)?.as_ref()?.get(v)
    }

    /// The members of the type of `c` in version `v`, or the values of their
    /// `property`.
    fn members(&self, c: &Candidate, v: usize, property: Option<&str>) -> Option<Members<'s>> {
        let module = self.module(c.home, v)?;
        let decl = module.types.get(c.name)?;
        (module.times_bound(c.name) == 1).then(|| decl.members(property))?
    }

    /// The members of the type of `c` for every switch in its users.
    fn tables(&self, c: &Candidate) -> Tables<'s> {
        let mut out = Tables::new();
        for &file in &c.users {
            for v in [BASE, OURS, THEIRS, MERGED] {
                for site in self.module(file, v).iter().flat_map(|m| &m.sites) {
                    out.entry(site.property).or_insert_with(|| {
                        [BASE, OURS, THEIRS, MERGED].map(|v| self.members(c, v, site.property))
                    });
                }
            }
        }
        out
    }

    /// The only file of the merge that the import `source` in version `v` of
    /// `file` can name.
    fn imported_file(&self, file: usize, v: usize, source: &str) -> Option<usize> {
        let importer = self.files.get(file)?.path;
        let mut homes = self.files.iter().enumerate().filter(|(_, f)| {
            !f.src[v].is_empty() && resolves_to(importer, source, f.path) == Some(true)
        });
        let (home, _) = homes.next()?;
        homes.next().is_none().then_some(home)
    }

    /// The files that the switches of `users` import their functions from.
    fn imported_helpers(&self, users: &BTreeSet<usize>) -> BTreeSet<usize> {
        let mut out = BTreeSet::new();
        for &file in users {
            for v in [BASE, OURS, THEIRS, MERGED] {
                let Some(module) = self.module(file, v) else {
                    continue;
                };
                for (name, _) in module.sites.iter().filter_map(|site| site.helper) {
                    if let Some((source, _)) = module.imports.get(name) {
                        out.extend(self.imported_file(file, v, source));
                    }
                }
            }
        }
        out
    }

    /// What [`World::outside`] needs for the new switches on the types of
    /// `candidates`. `all` has every file of the merge: an import that can name
    /// one of them, in any language or version, is not looked up. Without such a
    /// switch, `repo` is not asked.
    fn read_outside(
        &self,
        candidates: &[Candidate],
        all: &[FileAnalysis],
        repo: &dyn RepoFiles,
    ) -> HashMap<(usize, &'s str), Functions> {
        let mut wanted = BTreeSet::new();
        for c in candidates {
            let tables = self.tables(c);
            for &file in &c.users {
                let importer = self.files.get(file).and_then(|f| f.path);
                let source = |v: usize, site: &Site<'s>| {
                    let (source, _) = self.module(file, v)?.imports.get(site.helper?.0)?;
                    let known = |f: &FileAnalysis| {
                        f.path
                            .map_or(Some(true), |path| can_name(importer, source, path))
                    };
                    // Also not for a package, which can name none of them.
                    all.iter()
                        .all(|f| known(f) == Some(false))
                        .then_some(*source)
                };
                let sites = self.sites(file, MERGED, c, &tables).unwrap_or_default();
                if !sites.iter().any(|s| {
                    source(MERGED, s.site).is_some() && self.lacks_added(c, file, s, &tables)
                }) {
                    continue;
                }
                // An old switch may be broken already, by another function.
                for v in [BASE, OURS, THEIRS, MERGED] {
                    let sites = self.module(file, v).map_or(&[][..], |m| &m.sites);
                    wanted.extend(sites.iter().filter_map(|s| Some((file, source(v, s)?))));
                }
            }
        }
        let mut listed = HashMap::new();
        let mut importers: BTreeMap<String, Vec<(usize, &'s str)>> = BTreeMap::new();
        for (file, source) in wanted {
            let importer = self.files.get(file).and_then(|f| f.path);
            let path = importer.and_then(|i| outside_file(i, source, repo, &mut listed));
            if let Some(path) = path {
                importers.entry(path).or_default().push((file, source));
            }
        }
        let mut out = HashMap::new();
        if importers.is_empty() {
            return out;
        }
        let paths: Vec<String> = importers.keys().cloned().collect();
        let texts = repo.read(&paths);
        if texts.len() != paths.len() {
            return out;
        }
        for ((path, imports), text) in importers.into_iter().zip(texts) {
            let Some(functions) = text.and_then(|text| exported_functions(&path, &text)) else {
                continue;
            };
            out.extend(imports.into_iter().map(|key| (key, Rc::clone(&functions))));
        }
        out
    }

    /// The file of the merge that declares the function `name` of version `v` of
    /// `file`, or `None` for an unchanged one, its name there, and the function.
    fn function(
        &self,
        file: usize,
        v: usize,
        name: &'s str,
    ) -> Option<(Option<usize>, &'s str, &Function)> {
        let module = self.module(file, v)?;
        if module.times_bound(name) != 1 {
            return None;
        }
        if let Some(function) = module.functions.get(name) {
            return Some((Some(file), name, function));
        }
        let (source, original) = module.imports.get(name)?;
        let Some(home) = self.imported_file(file, v, source) else {
            let there = self.outside.get(&(file, *source))?;
            return Some((None, *original, there.get(*original)?));
        };
        let there = self.module(home, v)?;
        let function = there.functions.get(original)?;
        (function.exported && there.times_bound(original) == 1).then_some((
            Some(home),
            *original,
            function,
        ))
    }

    /// Whether the parameter of `helper` in version `v` of `file` is known to be
    /// a `never`.
    fn takes_never(&self, file: usize, v: usize, (name, index): Helper<'s>) -> bool {
        self.function(file, v, name)
            .is_some_and(|(_, _, f)| f.never.get(index) == Some(&true))
    }

    /// Whether another file may add an overload to `helper` in the merge.
    fn overloaded_elsewhere(&self, file: usize, (name, _): Helper<'s>) -> bool {
        self.function(file, MERGED, name)
            .map_or(true, |(home, name, _)| match home {
                Some(home) => declared_elsewhere(self.files, self.opaque, home, name),
                // A changed file that doesn't parse has no path here, and may be
                // the one that the import names.
                None => {
                    augmented(self.files, self.opaque, name)
                        || self
                            .opaque
                            .iter()
                            .any(|text| text.contains("export") && mentions(text, name))
                }
            })
    }

    /// Whether `name` in version `v` of `file` is the type of `c`.
    fn names(&self, file: usize, v: usize, name: &str, c: &Candidate) -> Option<bool> {
        let module = self.module(file, v)?;
        if module.times_bound(name) != 1 {
            return None;
        }
        if module.types.contains_key(name) {
            return Some(file == c.home && name == c.name);
        }
        let (source, exported) = module.imports.get(name)?;
        let home = self.imported_file(file, v, source)?;
        let decl = self.module(home, v)?.types.get(exported)?;
        Some(home == c.home && *exported == c.name && decl.exported)
    }

    /// The readable switches in version `v` of `file` on the type of `c`.
    fn sites(
        &self,
        file: usize,
        v: usize,
        c: &Candidate,
        tables: &Tables<'s>,
    ) -> Option<Vec<Resolved<'_, 's>>> {
        let module = self.module(file, v)?;
        let found = module.sites.iter().filter_map(|site| {
            if self.names(file, v, site.ty, c) != Some(true) {
                return None;
            }
            let members = tables.get(&site.property)?.get(v)?.as_ref()?;
            let missing = members.missing(&site.cases)?;
            let checked = site.helper.map_or(true, |h| self.takes_never(file, v, h));
            Some(Resolved {
                site,
                missing,
                checked,
            })
        });
        Some(found.collect())
    }

    /// Whether the merged switch `found` of `file` is new and lacks only members
    /// that the side of `c` added.
    fn lacks_added(
        &self,
        c: &Candidate,
        file: usize,
        found: &Resolved<'_, 's>,
        tables: &Tables<'s>,
    ) -> bool {
        let Resolved { site, missing, .. } = found;
        let (x, y) = (c.side.version(), c.side.other().version());
        !missing.is_empty()
            && !site.silenced
            && missing
                .iter()
                .all(|key| added(tables, site.property, key, x, y))
            && is_new(self.files, file, site, x, y)
    }

    fn report(&self, c: &Candidate, out: &mut Vec<Finding>) {
        let y = c.side.other().version();
        let tables = self.tables(c);
        for &file in &c.users {
            let [Some(base), Some(ours), Some(theirs), Some(merged)] =
                [BASE, OURS, THEIRS, MERGED].map(|v| self.sites(file, v, c, &tables))
            else {
                continue;
            };
            // Broken before the merge.
            let mut inputs = base.iter().chain(&ours).chain(&theirs);
            if inputs.any(|s| s.checked && !s.missing.is_empty()) {
                continue;
            }
            for found in merged.iter().filter(|s| s.checked) {
                let Resolved { site, missing, .. } = found;
                if !self.lacks_added(c, file, found, &tables)
                    || site
                        .helper
                        .is_some_and(|helper| self.overloaded_elsewhere(file, helper))
                    || taken_out(self.files, file, site, c.name, y)
                {
                    continue;
                }
                out.push(Finding {
                    path: self
                        .files
                        .get(file)
                        .and_then(|f| f.path)
                        .map(str::to_string),
                    kind: FindingKind::MissingField,
                    symbol: c.name.to_string(),
                    side: Some(c.side),
                    message: message(c, missing, site.line),
                });
            }
        }
    }
}

fn message(c: &Candidate, missing: &[Key], line: usize) -> String {
    let mut to = format!(" to `{}`", c.name);
    let mut names = Vec::new();
    for key in missing {
        names.push(match key {
            Key::Member(m) => {
                to.clear();
                format!("`{}.{m}`", c.name)
            }
            Key::Str(text) => format!("`\"{text}\"`"),
            Key::Num(number) => format!("`{number}`"),
        });
    }
    format!(
        "{} added {}{to}, but {} added a `switch` with a `never` check that lacks {} (line {line})",
        c.side.name(),
        names.join(", "),
        c.side.other().name(),
        if missing.len() == 1 { "it" } else { "them" }
    )
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    /// The findings, and the most source bytes parsed again at once, with every
    /// syntax tree dropped: 0 means the check read no tree.
    fn run_dropped(files: &[(&str, [&str; 4])]) -> (usize, usize) {
        run_dropped_in(files, None)
    }

    fn run_dropped_in(files: &[(&str, [&str; 4])], repo: Option<&dyn RepoFiles>) -> (usize, usize) {
        let files: Vec<FileAnalysis> = files
            .iter()
            .map(|(path, [base, ours, theirs, merged])| {
                let versions = FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged,
                };
                analyze_file(&versions, false).expect("parses")
            })
            .collect();
        let mut out = Vec::new();
        let bytes = reparsed::peak_of(|| run(&files, &[], repo, &mut out));
        (out.len(), bytes)
    }

    #[test]
    fn reads_no_tree_without_both_changes() {
        let e = "export enum E {\n  A = 'a',\n}\n";
        let e2 = "export enum E {\n  A = 'a',\n  B = 'b',\n}\n";
        let l = "import { E } from './e';\nexport function g(e: E) {\n  switch (e) {\n    \
                 case E.A:\n      return 1;\n    default:\n      const x: never = e;\n  }\n}\n";
        let other = "export function f() {\n  return 1;\n}\n";
        let edited = format!("{l}{other}");
        let iface = "export interface I {\n  a: string;\n}\n";
        let iface2 = "export interface I {\n  a: string;\n  b: 'c';\n}\n";

        let (found, bytes) = run_dropped(&[("e.ts", [e, e2, e, e2]), ("b.ts", ["", "", l, l])]);
        assert_eq!(found, 1);
        assert!(bytes > 0, "the counter must see a tree that is read");

        for (name, files) in [
            (
                "no enum change",
                [("e.ts", [e; 4]), ("b.ts", ["", "", l, l])],
            ),
            (
                "no change beside a switch",
                [("e.ts", [e, e2, e, e2]), ("b.ts", [l; 4])],
            ),
            (
                "one side changed both",
                [("e.ts", [e, e2, e, e2]), ("b.ts", [l, &edited, l, &edited])],
            ),
            (
                "another type",
                [
                    ("e.ts", [iface, iface2, iface, iface2]),
                    ("b.ts", ["", "", l, l]),
                ],
            ),
        ] {
            assert_eq!(run_dropped(&files), (0, 0), "{name}");
        }

        // The same for a property of the parameter, and for `satisfies`.
        let s = "export type S = { k: 'a' } | { k: 'b' };\n";
        let s2 = "export type S = { k: 'a' } | { k: 'b' } | { k: 'c' };\n";
        let l = "import { S } from './s';\nexport function g(s: S) {\n  switch (s.k) {\n    \
                 case 'a':\n    case 'b':\n      return 1;\n    default:\n      s satisfies never;\n  \
                 }\n}\n";
        let edited = format!("{l}{other}");
        let (found, bytes) = run_dropped(&[("s.ts", [s, s2, s, s2]), ("b.ts", ["", "", l, l])]);
        assert_eq!(found, 1);
        assert!(bytes > 0, "the counter must see a tree that is read");
        for (name, files) in [
            (
                "no union change",
                [("s.ts", [s; 4]), ("b.ts", ["", "", l, l])],
            ),
            (
                "no change beside a property switch",
                [("s.ts", [s, s2, s, s2]), ("b.ts", [l; 4])],
            ),
            (
                "one side changed both files",
                [("s.ts", [s, s2, s, s2]), ("b.ts", [l, &edited, l, &edited])],
            ),
            (
                "an old switch that was renamed",
                [
                    ("s.ts", [s, s2, s, s2]),
                    (
                        "b.ts",
                        [&l.replace("g(", "h("), &l.replace("g(", "h("), l, l],
                    ),
                ],
            ),
        ] {
            assert_eq!(run_dropped(&files), (0, 0), "{name}");
        }

        // The same through a function of the type's file.
        let helper = "export function g(x: never): never {\n  throw x;\n}\n";
        let (h, h2) = (format!("{e}{helper}"), format!("{e2}{helper}"));
        let (h, h2) = (h.as_str(), h2.as_str());
        let l = "import { E, g } from './e';\nexport function f(e: E) {\n  switch (e) {\n    \
                 case E.A:\n      return 1;\n    default:\n      return g(e);\n  }\n}\n";
        let (found, bytes) = run_dropped(&[("e.ts", [h, h2, h, h2]), ("b.ts", ["", "", l, l])]);
        assert_eq!(found, 1);
        assert!(bytes > 0, "the counter must see a tree that is read");

        let plain = helper.replace("never", "unknown");
        let (p, p2) = (format!("{e}{plain}"), format!("{e2}{plain}"));
        let (p, p2) = (p.as_str(), p2.as_str());
        let aside = "export type N = never;\n";
        for (name, files) in [
            (
                "no member added",
                [
                    ("e.ts", [h; 4]),
                    ("b.ts", ["", "", l, l]),
                    ("n.ts", [""; 4]),
                ],
            ),
            (
                "an old switch",
                [
                    ("e.ts", [h, h2, h, h2]),
                    ("b.ts", [l; 4]),
                    ("n.ts", [""; 4]),
                ],
            ),
            (
                "no function has a never",
                [
                    ("e.ts", [p, p2, p, p2]),
                    ("b.ts", ["", "", l, l]),
                    ("n.ts", [aside; 4]),
                ],
            ),
        ] {
            assert_eq!(run_dropped(&files), (0, 0), "{name}");
        }
    }

    /// A repository whose only file is `n.ts`, that counts how often it is asked.
    #[derive(Default)]
    struct Counting(std::cell::Cell<usize>);

    impl RepoFiles for Counting {
        fn files_in(&self, dir: &str) -> Option<Vec<String>> {
            self.0.set(self.0.get() + 1);
            Some(match dir {
                "" => vec!["n.ts".to_string()],
                _ => Vec::new(),
            })
        }

        fn read(&self, paths: &[String]) -> Vec<Option<String>> {
            self.0.set(self.0.get() + 1);
            let text = "export function assertNever(x: never): never {\n  throw x;\n}\n";
            paths.iter().map(|_| Some(text.to_string())).collect()
        }
    }

    #[test]
    fn asks_the_repository_only_after_both_changes() {
        let s = "export type S = { k: 'a' } | { k: 'b' };\n";
        let s2 = "export type S = { k: 'a' } | { k: 'b' } | { k: 'c' };\n";
        let head = "import { S } from './s';\nimport { assertNever } from './n';\n";
        let l = format!(
            "{head}export function g(s: S) {{\n  switch (s.k) {{\n    case 'a':\n    case 'b':\n      \
             return 1;\n    default:\n      return assertNever(s);\n  }}\n}}\n"
        );
        let l = l.as_str();
        let run_in = |files: &[(&str, [&str; 4])]| {
            let repo = Counting::default();
            let (found, bytes) = run_dropped_in(files, Some(&repo));
            (found, bytes, repo.0.get())
        };
        let (found, bytes, asked) = run_in(&[("s.ts", [s, s2, s, s2]), ("b.ts", ["", "", l, l])]);
        assert_eq!((found, asked), (1, 3), "two directories and one file");
        assert!(bytes > 0, "the counter must see a tree that is read");

        let old = l.replace("g(", "h(");
        let edited = format!("{l}export const y = 1;\n");
        for (name, files) in [
            (
                "no member added",
                [("s.ts", [s; 4]), ("b.ts", ["", "", l, l])],
            ),
            (
                "no new switch",
                [("s.ts", [s, s2, s, s2]), ("b.ts", [l, l, &edited, &edited])],
            ),
            (
                "an old switch that was renamed",
                [("s.ts", [s, s2, s, s2]), ("b.ts", [&old, &old, l, l])],
            ),
        ] {
            assert_eq!(run_in(&files), (0, 0, 0), "{name}");
        }
    }
}
