//! Part of check 5, [`FindingKind::MissingField`]: one side changes what a
//! TypeScript or JavaScript function returns, while the other side adds a
//! destructuring of the old result (bead yonk-1lp83.209). Each side builds; the
//! merge does not. Reported are:
//!
//! - `const { x } = load()` after the key `x` is gone from the returned object,
//!   also when the function now returns an array;
//! - `const [n, set] = useK()` after an array or tuple became an object;
//! - `const [n, s] = f()` after a tuple lost the element that `s` reads, in
//!   TypeScript only (`TS2493`).
//!
//! The use is in the file that declares the function or in one that imports it
//! by name. It is `await load()` if the function is `async`, and only then.
//!
//! What a function returns is known from its return type, when that is an
//! object, array or tuple type written in place, or else from its only
//! `return`, when that is an object or array literal and a statement of the
//! function's own block (or from the expression that is an arrow function's
//! body). An array literal is a tuple if it is `as const`.
//!
//! A finding here can make the merge driver refuse a clean merge, so every
//! doubt means no finding:
//!
//! - The function is a top-level declaration, or a `const` without a type
//!   that is directly a function. It is declared once (no overloads), is no
//!   generator, and is known in all four versions.
//! - A spread, or a computed, numeric or escaped key makes a result unknown.
//!   So does an index signature. An optional key counts as present.
//! - A key that every object has (`toString`) is never gone, nor is one that
//!   every array has (`length`) from a result that is now an array.
//! - In JavaScript a key with a default (`{ x = 1 }`) is not reported.
//!   TypeScript rejects it all the same.
//! - The length of a tuple with a rest element, or of a literal with a hole,
//!   is unknown, and an array that is no tuple has none. An optional element
//!   counts as present.
//! - Holes, a rest and elements with a default (`[n, s = 1]`) read nothing that
//!   must be there: TypeScript accepts them on a shorter tuple. A pattern that
//!   was too long for the old tuple already is not reported.
//! - A declaration with a type (`const { x }: T = load()`) is not judged.
//! - Every mention of the name in the file with the use, and in the file that
//!   declares it, is on a short list of uses that can't give it another
//!   meaning there ([`is_harmless`]).
//! - The import is a relative path that names one file of the merge, in the
//!   same language (TypeScript or JavaScript). If that is an index file, no
//!   file outside the merge may win over it ([`before_index`]).
//! - The file turns off no type errors (`@ts-ignore` and the like), and one
//!   that imports the function mocks no modules.
//! - The side that changed the function has no such use left itself.
//!
//! Missed: named types (also ones declared in the merge), unions and
//! `Promise<..>`, methods, default and namespace imports, `require`,
//! re-exports, path aliases, a result kept in a variable first
//! (`const r = load(); r.x`), assignments (`({ x } = load())`), nested patterns
//! whose outer key or element is still there, patterns inside a rest
//! (`[...[a, b]]`), an array that became a tuple, tuples with a rest or a
//! spread, a tuple whose length both sides changed, and files outside the merge.
//!
//! Which function changed is read from the entities' texts, and whether the
//! other side can have added a destructuring from its text, so a merge without
//! both walks no tree and parses nothing again.

use super::fields::ts_object_members;
use super::keys_ecma::resolves_to;
use super::moved_import_ecma::{before_index, not_shadowed};
use super::{
    def_texts, mentions, node_field, plain_string, strip_dup_suffix, unwrapped, uses_ts, walk,
    FileAnalysis, Finding, FindingKind, MergeSide, RepoFiles, BASE, MERGED,
};
use crate::{EntityKind, Language};
use std::collections::{BTreeSet, HashMap};
use tree_sitter::{Node, Tree};

/// The longest destructuring, in characters, that a message quotes in full.
const MAX_QUOTED: usize = 60;

/// Keys that every object has.
const OBJECT_MEMBERS: [&str; 12] = [
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
    "__proto__",
    "constructor",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
];

/// Keys that every array has besides those.
const ARRAY_MEMBERS: [&str; 37] = [
    "at",
    "concat",
    "copyWithin",
    "entries",
    "every",
    "fill",
    "filter",
    "find",
    "findIndex",
    "findLast",
    "findLastIndex",
    "flat",
    "flatMap",
    "forEach",
    "includes",
    "indexOf",
    "join",
    "keys",
    "lastIndexOf",
    "length",
    "map",
    "pop",
    "push",
    "reduce",
    "reduceRight",
    "reverse",
    "shift",
    "slice",
    "some",
    "sort",
    "splice",
    "toReversed",
    "toSorted",
    "toSpliced",
    "unshift",
    "values",
    "with",
];

/// Findings, each with the paths of which none may exist ([`not_shadowed`]).
type Found = Vec<(Finding, BTreeSet<String>)>;

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    _opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let mut found = Found::new();
    for home in 0..files.len() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            check_home(files, home, side, &mut found);
        }
    }
    if !found.is_empty() {
        out.extend(not_shadowed(files, repo, found));
    }
}

/// Whether `a` and `b` are both TypeScript or both JavaScript.
fn same_language(a: Language, b: Language) -> bool {
    uses_ts(a) && uses_ts(b) && (a == Language::JavaScript) == (b == Language::JavaScript)
}

/// Report the destructurings that `side`'s changes to the functions of
/// `files[home]` break.
fn check_home(files: &[FileAnalysis], home: usize, side: MergeSide, out: &mut Found) -> Option<()> {
    let f = files.get(home)?;
    let (x, y) = (side.version(), side.other().version());
    // Texts and entities only: most merges stop here, before any tree is read.
    let names = candidates(files, f, x, y);
    if names.is_empty() {
        return None;
    }
    let results = |v: usize| Some(functions(&*f.tree(v)?, f.src[v], &names));
    let (base, after) = (results(BASE)?, results(x)?);
    // Only what breaks a use of the base can break one in the merge.
    let may_break = names.iter().any(|name| {
        let (b, a) = (known(&base, name), known(&after, name));
        matches!((b, a), (Some(b), Some(a)) if change(b, a, b, a).is_some())
    });
    if !may_break {
        return None;
    }
    let (using, merged) = (results(y)?, results(MERGED)?);
    for name in names {
        let (Some(b), Some(a), Some(u), Some(m)) = (
            known(&base, name),
            known(&after, name),
            known(&using, name),
            known(&merged, name),
        ) else {
            continue;
        };
        let Some(change) = change(b, a, u, m) else {
            continue;
        };
        let target = Target {
            files,
            home,
            name,
            exported: exports(&*f.tree(MERGED)?, f.src[MERGED], name),
            is_async: b.is_async,
            change,
        };
        target.report(side, out);
    }
    Some(())
}

/// The functions of `f` of which version `x` may have changed the result, and
/// version `y` may have added a destructuring.
fn candidates<'f>(
    files: &[FileAnalysis],
    f: &'f FileAnalysis,
    x: usize,
    y: usize,
) -> BTreeSet<&'f str> {
    if !uses_ts(f.lang)
        || f.src[x] == f.src[BASE]
        || f.src[MERGED] == f.src[y]
        || !(0..4).all(|v| f.tree_ok(v))
    {
        return BTreeSet::new();
    }
    let users: Vec<&FileAnalysis> = files
        .iter()
        .filter(|g| {
            same_language(f.lang, g.lang) && g.src[y] != g.src[BASE] && has_destructuring(g.src[y])
        })
        .collect();
    if users.is_empty() {
        return BTreeSet::new();
    }
    let changed = |name: &str| {
        let (before, after) = (def_texts(f, BASE, name), def_texts(f, x, name));
        let ([before], [after]) = (before.as_slice(), after.as_slice()) else {
            return false;
        };
        before != after && shape_text(before) != shape_text(after)
    };
    let may_be_used = |name: &str| {
        users
            .iter()
            .any(|g| mentions(g.src[y], name) && mentions(g.src[MERGED], name))
    };
    f.entities[x]
        .iter()
        .filter(|e| matches!(e.kind, EntityKind::Function | EntityKind::Constant))
        .map(|e| strip_dup_suffix(&e.name))
        // Neither a member nor something in a block.
        .filter(|name| !name.contains(['.', '/']))
        .filter(|name| changed(name) && may_be_used(name))
        .collect()
}

/// Whether `text` may destructure something: a `}` or `]`, then a single `=`.
fn has_destructuring(text: &str) -> bool {
    text.match_indices(['}', ']']).any(|(i, _)| {
        text.get(i + 1..)
            .and_then(|rest| rest.trim_start().strip_prefix('='))
            .is_some_and(|rest| !rest.starts_with(['=', '>']))
    })
}

/// The part of a function's text that says what it returns: its return type,
/// or else everything from its first `return` on. All of `text` if that can't
/// be told, so that a change to it is looked at.
fn shape_text(text: &str) -> &str {
    result_part(text).unwrap_or(text)
}

fn result_part(text: &str) -> Option<&str> {
    let text = without_comments(text)?;
    let open = text.find('(')?;
    let before = text.get(..open)?;
    if ["<", "=>", "//", "/*"].iter().any(|s| before.contains(s)) {
        return None;
    }
    let rest = text.get(open..)?;
    let rest = rest.get(group_end(rest)?..)?.trim_start();
    if let Some(annotation) = rest.strip_prefix(':') {
        let annotation = annotation.trim_start();
        let group = match annotation.starts_with(['{', '[']) {
            true => group_end(annotation)?,
            false => 0,
        };
        let tail = annotation.get(group..)?;
        let end = [tail.find('{'), tail.find("=>")]
            .into_iter()
            .flatten()
            .min()?;
        return annotation.get(..group + end);
    }
    if let Some(body) = rest.strip_prefix("=>") {
        if !body.trim_start().starts_with('{') {
            return Some(body); // The body is the result.
        }
    } else if !rest.starts_with('{') {
        return None;
    }
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let first = rest.match_indices("return").map(|(i, _)| i).find(|&i| {
        let (before, after) = (rest.get(..i), rest.get(i + "return".len()..));
        !before.is_some_and(|t| t.ends_with(is_word))
            && !after.is_some_and(|t| t.starts_with(is_word))
    });
    rest.get(first.unwrap_or(0)..)
}

/// `text` without the comments before it.
fn without_comments(text: &str) -> Option<&str> {
    let mut text = text.trim_start();
    loop {
        let (start, end) = match text.get(..2) {
            Some("/*") => (2, "*/"),
            Some("//") => (2, "\n"),
            _ => return Some(text),
        };
        text = text.get(start..)?.split_once(end)?.1.trim_start();
    }
}

/// Where the bracket that `text` starts with is closed; `None` if that can't be
/// told, as a string, comment or regular expression may hold a bracket.
fn group_end(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (i, c) in text.char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            '"' | '\'' | '`' | '/' => return None,
            _ => {}
        }
    }
    None
}

type Names<'a> = BTreeSet<&'a str>;

enum Shape<'a> {
    /// An object with these keys.
    Object(Names<'a>),
    /// An array, with its length if it is a tuple of a known one.
    Array(Option<usize>),
}

/// What a function returns.
struct Returned<'a> {
    shape: Shape<'a>,
    is_async: bool,
}

/// The functions of one version by name; `None` if one can't be judged.
type Functions<'a> = HashMap<&'a str, Option<Returned<'a>>>;

/// What function `name` returns, if known.
fn known<'s, 'a>(functions: &'s Functions<'a>, name: &str) -> Option<&'s Returned<'a>> {
    functions.get(name)?.as_ref()
}

/// What a side did to a function's result.
enum Change<'a> {
    /// It removed these keys.
    Removed(Names<'a>),
    /// It made an array an object.
    ToObject,
    /// It made a tuple of length `from` one of length `to`.
    Shorter { from: usize, to: usize },
}

/// What `x` changed, in the merge too, that breaks a destructuring written for
/// both `base` and `y`.
fn change<'a>(
    base: &Returned<'a>,
    x: &Returned<'a>,
    y: &Returned<'a>,
    merged: &Returned<'a>,
) -> Option<Change<'a>> {
    if [x, y, merged].iter().any(|r| r.is_async != base.is_async) {
        return None;
    }
    let has = |r: &Returned, key: &str| {
        OBJECT_MEMBERS.contains(&key)
            || match &r.shape {
                Shape::Object(keys) => keys.contains(key),
                Shape::Array(_) => ARRAY_MEMBERS.contains(&key),
            }
    };
    match (&base.shape, &y.shape) {
        (Shape::Object(old), Shape::Object(kept)) => {
            let gone: Names = old
                .intersection(kept)
                .copied()
                .filter(|key| !has(x, key) && !has(merged, key))
                .collect();
            (!gone.is_empty()).then_some(Change::Removed(gone))
        }
        (Shape::Array(from), Shape::Array(kept)) => match (&x.shape, &merged.shape) {
            (Shape::Object(_), Shape::Object(_)) => Some(Change::ToObject),
            (Shape::Array(to), Shape::Array(now)) if from == kept && to == now => {
                let (from, to) = ((*from)?, (*to)?);
                (to < from).then_some(Change::Shorter { from, to })
            }
            _ => None,
        },
        _ => None,
    }
}

/// The top-level functions of the module that are in `names`.
fn functions<'a>(tree: &Tree, src: &'a str, names: &BTreeSet<&str>) -> Functions<'a> {
    let mut out = Functions::new();
    let mut add = |named: Node, function: Option<Node>| {
        if let Some(name) = node_field(named, "name", src).filter(|n| names.contains(n)) {
            let found = function.and_then(|f| returned(f, src));
            // A name declared twice is not known.
            out.entry(name).and_modify(|p| *p = None).or_insert(found);
        }
    };
    let root = tree.root_node();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        let node = match statement.kind() {
            "export_statement" => statement.child_by_field_name("declaration"),
            _ => Some(statement),
        };
        let Some(node) = node else {
            continue;
        };
        match node.kind() {
            "function_declaration" => add(node, Some(node)),
            // An overload, or a function that returns an iterator.
            "function_signature" | "generator_function_declaration" => add(node, None),
            "lexical_declaration" | "variable_declaration" => {
                let constant = node_field(node, "kind", src) == Some("const");
                let mut c = node.walk();
                for declarator in node.named_children(&mut c) {
                    // An annotation says more than the value.
                    let function = declarator.child_by_field_name("value").filter(|v| {
                        constant
                            && declarator.child_by_field_name("type").is_none()
                            && matches!(v.kind(), "arrow_function" | "function_expression")
                    });
                    add(declarator, function);
                }
            }
            _ => {}
        }
    }
    out
}

/// What `function` returns; `None` if that can't be read for certain.
fn returned<'a>(function: Node, src: &'a str) -> Option<Returned<'a>> {
    let shape = match function.child_by_field_name("return_type") {
        Some(written) if written.kind() == "type_annotation" => {
            type_shape(first_child(written)?, src)?
        }
        Some(_) => return None, // `asserts p`
        None => literal_shape(result(function)?, src)?,
    };
    Some(Returned {
        shape,
        is_async: has_child(function, "async"),
    })
}

/// The shape of an object, array or tuple type written in place.
fn type_shape<'a>(mut written: Node, src: &'a str) -> Option<Shape<'a>> {
    while written.kind() == "readonly_type" {
        written = first_child(written)?;
    }
    match written.kind() {
        "array_type" => Some(Shape::Array(None)),
        "tuple_type" => Some(Shape::Array(tuple_length(written, src))),
        "object_type" => ts_object_members(written, src)
            .into_iter()
            .map(|member| member.name.filter(|n| is_plain(n)))
            .collect::<Option<_>>()
            .map(Shape::Object),
        _ => None,
    }
}

/// The length of a tuple type; `None` if it has a rest element, named or not.
fn tuple_length(tuple: Node, src: &str) -> Option<usize> {
    let elements = elements(tuple).0;
    let fixed = |(_, n): &(usize, Node)| {
        src.get(n.byte_range())
            .is_some_and(|text| !text.starts_with("..."))
    };
    elements.iter().all(fixed).then_some(elements.len())
}

/// The length of an array literal without a spread; `None` if it has a hole.
fn literal_length(array: Node) -> Option<usize> {
    let (elements, commas) = elements(array);
    let in_place = elements.iter().enumerate().all(|(i, (at, _))| i == *at);
    // One comma may trail.
    (in_place && commas <= elements.len()).then_some(elements.len())
}

/// The elements of an array literal, array pattern or tuple type, each with its
/// index, and the number of commas.
fn elements(list: Node) -> (Vec<(usize, Node)>, usize) {
    let (mut found, mut commas) = (Vec::new(), 0);
    let mut c = list.walk();
    for child in list.children(&mut c) {
        if child.kind() == "," {
            commas += 1;
        } else if child.is_named() && !child.is_extra() {
            found.push((commas, child));
        }
    }
    (found, commas)
}

/// The expression that `function` returns; `None` if it has several, or one
/// that it may not reach.
fn result(function: Node) -> Option<Node> {
    let body = function.child_by_field_name("body")?;
    if body.kind() != "statement_block" {
        return Some(body);
    }
    let mut only = None;
    let mut open = vec![body];
    while let Some(node) = open.pop() {
        match node.kind() {
            "return_statement" => {
                if only.replace(node).is_some() {
                    return None;
                }
            }
            // Their `return`s are their own.
            "function_declaration"
            | "function_expression"
            | "generator_function"
            | "generator_function_declaration"
            | "arrow_function"
            | "method_definition" => {}
            _ => {
                let mut c = node.walk();
                open.extend(node.named_children(&mut c));
            }
        }
    }
    let only = only.filter(|r| r.parent().is_some_and(|p| p.id() == body.id()))?;
    first_child(only)
}

/// The shape of an object or array literal, also in parentheses or `as const`.
fn literal_shape<'a>(mut value: Node, src: &'a str) -> Option<Shape<'a>> {
    let mut constant = false;
    loop {
        match value.kind() {
            "parenthesized_expression" => {}
            "as_expression" if has_child(value, "const") => constant = true,
            _ => break,
        }
        value = first_child(value)?;
    }
    match value.kind() {
        "object" => literal_keys(value, src).map(Shape::Object),
        "array" if has_child(value, "spread_element") => None,
        "array" if constant => Some(Shape::Array(literal_length(value))),
        "array" => Some(Shape::Array(None)),
        _ => None,
    }
}

/// The first child with a name that is not a comment.
fn first_child(node: Node) -> Option<Node> {
    let mut c = node.walk();
    let found = node.named_children(&mut c).find(|n| n.kind() != "comment");
    found
}

/// Whether a key's text is its name (`"\x61"` is `a`, and `0x1` is `1`), and an
/// ordinary one: `__proto__: p` adds the keys of `p`.
fn is_plain(key: &str) -> bool {
    !key.contains(['\\', '`'])
        && !key.starts_with(|c: char| c.is_ascii_digit())
        && key != "__proto__"
}

/// The name a key in an object literal or pattern stands for; `None` if it is
/// computed, numeric or escaped.
fn key_name<'a>(key: Node, src: &'a str) -> Option<&'a str> {
    match key.kind() {
        "property_identifier" | "shorthand_property_identifier" => src.get(key.byte_range()),
        _ => plain_string(key, src),
    }
    .filter(|name| is_plain(name))
}

/// A destructuring that the change breaks.
struct Broken<'f> {
    /// Its text, white space collapsed.
    text: String,
    /// The same with `..` for the names, for a message.
    short: String,
    /// The keys it reads that are gone.
    gone: Names<'f>,
}

/// Function `name`, which `files[home]` declares.
struct Target<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    home: usize,
    name: &'f str,
    /// The merged home file exports it under its name.
    exported: bool,
    is_async: bool,
    change: Change<'f>,
}

impl<'f> Target<'f, '_> {
    /// Report each file to which `side`'s other side added a broken
    /// destructuring, unless `side` itself has one or can't be judged.
    fn report(&self, side: MergeSide, out: &mut Found) {
        let (x, y) = (side.version(), side.other().version());
        let added: Vec<_> = (0..self.files.len())
            .filter_map(|i| Some((i, self.added(i, y)?)))
            .collect();
        // The merged home file may give the function another value.
        if added.is_empty() || self.broken(self.home, MERGED).is_none() {
            return;
        }
        let own = |i: usize| self.broken(i, x).is_some_and(|b| b.is_empty());
        if !(0..self.files.len()).all(own) {
            return;
        }
        for (i, uses) in added {
            if let Some(finding) = self.finding(i, side, &uses) {
                out.push((finding, self.winners(i)));
            }
        }
    }

    /// The broken destructurings of merged file `i` that version `y` added;
    /// `None` if there are none.
    fn added(&self, i: usize, y: usize) -> Option<Vec<Broken<'f>>> {
        let f = self.files.get(i)?;
        if f.src[y] == f.src[BASE] || !has_destructuring(f.src[y]) {
            return None;
        }
        let mut merged = self.broken(i, MERGED).filter(|b| !b.is_empty())?;
        let (using, base) = (self.broken(i, y)?, self.broken(i, BASE)?);
        let count = |uses: &[Broken], text: &str| uses.iter().filter(|u| u.text == text).count();
        merged.retain(|u| count(&using, &u.text) > count(&base, &u.text));
        (!merged.is_empty()).then_some(merged)
    }

    /// The broken destructurings in version `v` of file `i`; `None` if the file
    /// can't be judged.
    fn broken(&self, i: usize, v: usize) -> Option<Vec<Broken<'f>>> {
        let (f, home) = (self.files.get(i)?, self.files.get(self.home)?);
        let src = f.src[v];
        let mut out = Vec::new();
        if !same_language(f.lang, home.lang)
            || (i != self.home && !self.exported)
            || !mentions(src, self.name)
        {
            return Some(out);
        }
        if !f.tree_ok(v) {
            return None;
        }
        let tree = &*f.tree(v)?;
        let locals: Vec<&str> = if i == self.home {
            vec![self.name]
        } else {
            imports(tree, src, self.name)
                .into_iter()
                .filter(|(_, source)| self.is_home(f.path, source))
                .map(|(local, _)| local)
                .collect()
        };
        if locals.is_empty() {
            return Some(out);
        }
        let silenced = ["@ts-ignore", "@ts-expect-error", "@ts-nocheck"];
        if silenced.iter().any(|s| src.contains(s)) || (i != self.home && has_mock(src)) {
            return None;
        }
        let typed = f.lang != Language::JavaScript;
        let mut known = true;
        let mut declared = false;
        walk(tree, |node| {
            if !known {
                return;
            }
            if node.kind() == "variable_declarator" {
                out.extend(self.judge(node, src, &locals, typed));
            }
            if !is_name(node, src, &locals) {
                return;
            }
            let Some(parent) = node.parent() else {
                return;
            };
            if is_declaration(parent, node) {
                known = i == self.home && !declared && is_top_level(parent);
                declared = true;
            } else if parent.kind() != "call_expression" {
                known = is_harmless(parent, node);
            }
        });
        known.then_some(out)
    }

    /// `declarator`, if it destructures a call of one of `locals` in a way that
    /// the change breaks.
    fn judge(
        &self,
        declarator: Node,
        src: &str,
        locals: &[&str],
        typed: bool,
    ) -> Option<Broken<'f>> {
        let pattern = declarator.child_by_field_name("name")?;
        if declarator.child_by_field_name("type").is_some() {
            return None;
        }
        let gone = match (&self.change, pattern.kind()) {
            (Change::Removed(gone), "object_pattern") => {
                let read = read_keys(pattern, src, typed);
                let gone: Names = gone.iter().copied().filter(|k| read.contains(k)).collect();
                if gone.is_empty() {
                    return None;
                }
                gone
            }
            (Change::ToObject, "array_pattern") => Names::new(),
            (&Change::Shorter { from, to }, "array_pattern") => {
                // From `from` on, the old tuple was too short as well.
                if !(to..from).contains(&last_read(pattern)?) {
                    return None;
                }
                Names::new()
            }
            _ => return None,
        };
        let mut call = unwrapped(declarator.child_by_field_name("value")?);
        let awaited = call.kind() == "await_expression";
        if awaited {
            call = unwrapped(first_child(call)?);
        }
        if awaited != self.is_async || call.kind() != "call_expression" {
            return None;
        }
        let callee = call.child_by_field_name("function")?;
        let local = node_field(call, "function", src)?;
        if callee.kind() != "identifier" || !locals.contains(&local) {
            return None;
        }
        let keyword = declarator.parent()?.child(0)?;
        let keyword = src.get(keyword.byte_range())?;
        let words: Vec<&str> = src
            .get(declarator.byte_range())?
            .split_whitespace()
            .collect();
        let names = match self.change {
            Change::Removed(_) => "{ .. }",
            Change::ToObject | Change::Shorter { .. } => "[..]",
        };
        let wait = if awaited { "await " } else { "" };
        Some(Broken {
            text: format!("{keyword} {}", words.join(" ")),
            short: format!("{keyword} {names} = {wait}{local}(..)"),
            gone,
        })
    }

    /// Whether `source`, imported in the file at `importer`, is the declaring
    /// file and no other file of the merge.
    fn is_home(&self, importer: Option<&str>, source: &str) -> bool {
        let names = |f: &FileAnalysis| {
            uses_ts(f.lang) && resolves_to(importer, source, f.path) == Some(true)
        };
        self.files.get(self.home).is_some_and(names)
            && self.files.iter().filter(|f| names(f)).count() == 1
    }

    /// The files that would win over the declaring one for an import of the
    /// function in merged file `i`.
    fn winners(&self, i: usize) -> BTreeSet<String> {
        let (Some(f), Some(home)) = (self.files.get(i), self.files.get(self.home)) else {
            return BTreeSet::new();
        };
        let Some(tree) = f.tree(MERGED).filter(|_| i != self.home) else {
            return BTreeSet::new();
        };
        imports(&tree, f.src[MERGED], self.name)
            .into_iter()
            .flat_map(|(_, source)| before_index(f.path, source, home.path))
            .collect()
    }

    /// The finding for `uses`, which were added to file `i`.
    fn finding(&self, i: usize, side: MergeSide, uses: &[Broken]) -> Option<Finding> {
        let first = uses.first()?;
        // A backtick would end the quote.
        let text = if first.text.chars().count() > MAX_QUOTED || first.text.contains('`') {
            &first.short
        } else {
            &first.text
        };
        let what = match self.change {
            Change::Removed(_) => {
                let gone: Names = uses.iter().flat_map(|u| u.gone.iter().copied()).collect();
                format!(
                    "removed {} from what `{}` returns",
                    listed(&gone),
                    self.name
                )
            }
            Change::ToObject => {
                format!("made `{}` return an object instead of an array", self.name)
            }
            Change::Shorter { from, to } => format!(
                "made `{}` return a tuple of length {to} instead of {from}",
                self.name
            ),
        };
        Some(Finding {
            path: self.files.get(i)?.path.map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: self.name.to_string(),
            side: Some(side),
            message: format!(
                "{} {what}, but {} added `{text}`",
                side.name(),
                side.other().name(),
            ),
        })
    }
}

/// The keys that an object pattern reads and that must be there: all but
/// computed ones and, unless `typed`, those with a default.
fn read_keys<'a>(pattern: Node, src: &'a str, typed: bool) -> Names<'a> {
    let mut c = pattern.walk();
    pattern
        .named_children(&mut c)
        .filter_map(|entry| match entry.kind() {
            "shorthand_property_identifier_pattern" => src.get(entry.byte_range()),
            "object_assignment_pattern" if typed => node_field(entry, "left", src),
            "pair_pattern" => {
                let value = entry.child_by_field_name("value")?;
                if value.kind() == "assignment_pattern" && !typed {
                    return None;
                }
                key_name(entry.child_by_field_name("key")?, src)
            }
            _ => None,
        })
        .collect()
}

/// The last index that an array pattern reads and that must be there: not that
/// of a hole, a rest or an element with a default.
fn last_read(pattern: Node) -> Option<usize> {
    elements(pattern)
        .0
        .into_iter()
        .rfind(|(_, n)| !matches!(n.kind(), "rest_pattern" | "assignment_pattern"))
        .map(|(at, _)| at)
}

/// Whether a file mocks modules, so that an import may be a stand-in.
fn has_mock(src: &str) -> bool {
    [".mock", ".doMock", "mockModule", "mock.module"]
        .iter()
        .any(|m| src.contains(m))
}

/// The keys of the object literal `node`; `None` if it is something else or
/// may have keys that can't be read.
fn literal_keys<'a>(node: Node, src: &'a str) -> Option<Names<'a>> {
    if node.kind() != "object" {
        return None;
    }
    let mut keys = Names::new();
    let mut c = node.walk();
    for entry in node.named_children(&mut c) {
        let key = match entry.kind() {
            "comment" => continue,
            "pair" => entry.child_by_field_name("key")?,
            "method_definition" => entry.child_by_field_name("name")?,
            "shorthand_property_identifier" => entry,
            _ => return None, // A spread may pass anything.
        };
        keys.insert(key_name(key, src)?);
    }
    Some(keys)
}

/// Whether `node` is one of `names` as a value, or the name of a class, which
/// TypeScript's grammar makes a type.
fn is_name(node: Node, src: &str, names: &[&str]) -> bool {
    let kind = match node.kind() {
        "identifier"
        | "shorthand_property_identifier"
        | "shorthand_property_identifier_pattern" => true,
        "type_identifier" => node.parent().is_some_and(|p| {
            matches!(
                p.kind(),
                "class_declaration" | "abstract_class_declaration" | "class"
            )
        }),
        _ => false,
    };
    kind && src
        .get(node.byte_range())
        .is_some_and(|t| names.contains(&t))
}

/// Whether `node` is the name that the function or variable `parent` declares.
fn is_declaration(parent: Node, node: Node) -> bool {
    matches!(
        parent.kind(),
        "function_declaration" | "variable_declarator"
    ) && is_field(parent, "name", node)
}

/// Whether the mention `node` of the function neither binds the name again
/// nor can change the function.
fn is_harmless(parent: Node, node: Node) -> bool {
    match node.kind() {
        "shorthand_property_identifier" => return true, // `{ f }` only reads it.
        "identifier" => {}
        _ => return false,
    }
    match parent.kind() {
        "variable_declarator" => is_field(parent, "value", node),
        "assignment_expression" => is_field(parent, "right", node),
        "arrow_function" => is_field(parent, "body", node),
        "arguments" | "array" | "pair" | "return_statement" | "member_expression"
        | "import_specifier" | "export_specifier" | "export_statement" | "type_query"
        | "jsx_expression" | "as_expression" | "binary_expression" | "ternary_expression" => true,
        _ => false,
    }
}

fn is_field(parent: Node, field: &str, node: Node) -> bool {
    parent
        .child_by_field_name(field)
        .is_some_and(|n| n.id() == node.id())
}

fn has_child(node: Node, kind: &str) -> bool {
    let mut c = node.walk();
    let found = node.children(&mut c).any(|n| n.kind() == kind);
    found
}

/// Whether the function declaration or declarator `node` is a statement of the
/// module, exported or not.
fn is_top_level(node: Node) -> bool {
    let statement = match node.kind() {
        "variable_declarator" => node.parent(),
        _ => Some(node),
    };
    let around = match statement.and_then(|s| s.parent()) {
        Some(e) if e.kind() == "export_statement" => e.parent(),
        around => around,
    };
    around.is_some_and(|p| p.kind() == "program")
}

/// Whether the module exports its own value `name` under that name.
fn exports(tree: &Tree, src: &str, name: &str) -> bool {
    let root = tree.root_node();
    let mut c = root.walk();
    let found = root
        .named_children(&mut c)
        .filter(|n| {
            n.kind() == "export_statement"
                && n.child_by_field_name("source").is_none()
                && !has_child(*n, "default")
                && !has_child(*n, "type")
        })
        .any(|statement| {
            let mut c = statement.walk();
            let found = statement.named_children(&mut c).any(|part| {
                let item = match part.kind() {
                    "function_declaration" => return node_field(part, "name", src) == Some(name),
                    "lexical_declaration" => "variable_declarator",
                    "export_clause" => "export_specifier",
                    _ => return false,
                };
                let mut c = part.walk();
                let found = part.named_children(&mut c).any(|n| {
                    n.kind() == item
                        && n.child_by_field_name("alias").is_none()
                        && !has_child(n, "type")
                        && node_field(n, "name", src) == Some(name)
                });
                found
            });
            found
        });
    found
}

/// The local names a file's `import { name }` and `import { name as local }`
/// bind to a value, each with the module it comes from.
fn imports<'a>(tree: &Tree, src: &'a str, name: &str) -> Vec<(&'a str, &'a str)> {
    let mut out = Vec::new();
    let root = tree.root_node();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        if statement.kind() != "import_statement" || has_child(statement, "type") {
            continue;
        }
        let Some(source) = statement
            .child_by_field_name("source")
            .and_then(|s| plain_string(s, src))
        else {
            continue;
        };
        let mut c = statement.walk();
        for clause in statement.named_children(&mut c) {
            let mut c = clause.walk();
            for named in clause.named_children(&mut c) {
                let mut c = named.walk();
                for spec in named.named_children(&mut c) {
                    if spec.kind() == "import_specifier"
                        && !has_child(spec, "type")
                        && node_field(spec, "name", src) == Some(name)
                    {
                        let local = node_field(spec, "alias", src)
                            .or_else(|| node_field(spec, "name", src));
                        out.extend(local.map(|l| (l, source)));
                    }
                }
            }
        }
    }
    out
}

/// `` `a`, `b` and `c` ``.
fn listed(names: &Names) -> String {
    let mut out = String::new();
    for (i, name) in names.iter().enumerate() {
        if i > 0 {
            out.push_str(if i + 1 == names.len() { " and " } else { ", " });
        }
        out.push('`');
        out.push_str(name);
        out.push('`');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, FileVersions};
    use super::run;

    const LOAD: &str =
        "/** Loads (it). */\nexport function load(n = 1) {\n  const m = n;\n  return { x: m, y: 2 };\n}\n";
    const USE: &str = "import { load } from \"./a\";\n\nexport const { x } = load();\n";

    /// How many findings a merge has in which theirs edits `a.ts` from `base`
    /// to `theirs` and ours adds `user`, and how many parses they took.
    fn check(base: &str, theirs: &str, user: &str) -> (usize, usize) {
        let versions = [
            FileVersions {
                path: "a.ts",
                base,
                ours: base,
                theirs,
                merged: theirs,
            },
            FileVersions {
                path: "b.ts",
                base: "",
                ours: user,
                theirs: "",
                merged: user,
            },
        ];
        // Without kept trees, every tree the check asks for is a parse.
        let files: Vec<_> = versions
            .iter()
            .map(|f| analyze_file(f, false).expect("parses"))
            .collect();
        let parses = || crate::parse::CACHED_PARSES.with(|n| n.get());
        let before = parses();
        let mut out = Vec::new();
        run(&files, &[], None, &mut out);
        (out.len(), parses() - before)
    }

    #[test]
    fn it_parses_nothing_unless_a_result_changed_and_a_destructuring_was_added() {
        let typed = "export function load(): { x: number } {\n  return make(1);\n}\n";
        let renamed = LOAD.replace("x: m", "x2: m");
        let plain = "import { load } from \"./a\";\n\nexport const r = load();\n";
        for (name, base, theirs, user) in [
            ("the body", LOAD, LOAD.replace("m = n", "m = n + 1"), USE),
            ("a parameter", LOAD, LOAD.replace("n = 1", "n = 2"), USE),
            ("the comment", LOAD, LOAD.replace("(it)", "(them)"), USE),
            (
                "a typed body",
                typed,
                typed.replace("make(1)", "make(2)"),
                USE,
            ),
            (
                "a new function",
                LOAD,
                format!("{LOAD}\n{typed}").replace("load():", "g():"),
                USE,
            ),
            ("no destructuring", LOAD, renamed.clone(), plain),
        ] {
            assert_ne!(base, theirs, "{name}");
            assert_eq!(check(base, &theirs, user), (0, 0), "{name}");
        }
        let (found, parses) = check(LOAD, &renamed, USE);
        assert_eq!(found, 1);
        assert!(parses > 0, "the count above would miss a parse");
    }

    #[test]
    fn a_tuple_that_is_not_shorter_costs_nothing_more() {
        let user = "import { load } from \"./a\";\n\nexport const [n, s] = load();\n";
        let array = |result: &str| format!("export function load() {{\n  return {result};\n}}\n");
        let grown = check(&array("[1, 2]"), &array("[1, 2, 3]"), user);
        assert_eq!(grown.0, 0);
        let (base, longer) = (array("[1, 2] as const"), array("[1, 2, 3] as const"));
        assert_eq!(check(&base, &longer, user), grown);
        let (found, parses) = check(&longer, &array("[1] as const"), user);
        assert_eq!(found, 1);
        assert!(parses > grown.1, "a tuple that grew stops early");

        let typed = "export function load(): [number, string] {\n  return make(1);\n}\n";
        let body = typed.replace("make(1)", "make(2)");
        assert_eq!(check(typed, &body, user), (0, 0));
    }

    #[test]
    fn the_part_of_a_text_that_says_what_is_returned() {
        let part = super::shape_text;
        for (text, want) in [
            ("function f(): { x: 1 } { return g }", "{ x: 1 } "),
            ("const f = (a) : [A, B] => g", "[A, B] "),
            ("function f(a) { a(); return { x } }", "return { x } }"),
            (
                "const f = () => ({ g() { return 1 } })",
                " ({ g() { return 1 } })",
            ),
            ("function f() { returned() }", "{ returned() }"),
            // Doubt: everything.
            (
                "function f<T>() { return 1 }",
                "function f<T>() { return 1 }",
            ),
            (
                "function f(a = \")\") { return 1 }",
                "function f(a = \")\") { return 1 }",
            ),
            ("const f = a => a", "const f = a => a"),
            ("function f(", "function f("),
            ("/* é", "/* é"),
            ("é", "é"),
            ("", ""),
        ] {
            assert_eq!(part(text), want, "{text}");
        }
    }
}
