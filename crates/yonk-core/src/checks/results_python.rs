//! A Python unpacking with the old number of values that one side adds after
//! the other side changed how many values the function returns (bead
//! yonk-rgukv): `x, y = f()` with an `f` that now returns three. The call is
//! one of these (the second and third are bead yonk-1lp83.69, the fourth is
//! bead yonk-1lp83.129, the last two are bead yonk-1lp83.270):
//!
//! - `f()` in the file that defines the function or in one that imports it
//!   with `from M import f`;
//! - `a.f()` after a top-level `import a`, `m.f()` after `import a as m`, or
//!   `p.a.f()` after `import p.a` ([`Target::modules`]);
//! - `k.f()` for a method, where `k` is a parameter of the function around it,
//!   annotated with exactly the class: `k: K` ([`is_instance`]);
//! - `self.f()` in an undecorated method directly in the class, where `self` is
//!   its first parameter, whatever its name, and keeps its value ([`is_self`]);
//! - `K().f()`, with any arguments for `K` ([`is_new`]);
//! - `k.f()` after `k = K()`, the only binding of `k` in that function or
//!   module, in the same block as the call or one around it
//!   ([`is_new_local`]).
//!
//! The unpacking may also use the result in one of these ways (bead
//! yonk-1lp83.180):
//!
//! - `x, y = await f()` in an `async def`, if `f` is one ([`Target::result`]);
//! - `r = f()` and then `x, y = r`, where `r` has no other use in the function
//!   or module that assigns it, and the unpacking is a later statement of the
//!   same block or inside one ([`certain_unpacking`]). Only the first
//!   unpacking of an `r` counts: it raises before the next one runs.
//!
//! A finding here can make the merge driver refuse a clean merge, so every
//! doubt means no finding:
//!
//! - The function is top-level, or directly in a top-level class without bases
//!   ([`method_def`]). It is undecorated, defined once and no generator. It is
//!   `async` in every version or in none, and awaited if it is. In every
//!   version all its `return`s are plain tuples of one length, without `*`
//!   ([`tuple_size`]).
//! - The call is the whole right side of an assignment to exactly the old
//!   number of targets, none of them starred ([`unpacking`]).
//! - No `try` or `with` around it may expect the `ValueError` ([`guarded`]).
//! - The name has no other meaning in the calling file or the defining one,
//!   and neither may replace it at run time ([`REPLACES`]).
//! - The import is a statement of the module, or of the body of the function
//!   the call is in, and can only mean the defining file ([`Target::reaches`]).
//! - The first name of the module and the parameter have no other meaning
//!   where they are used. The module may get another name in a plain `Z = a`
//!   (bead yonk-1lp83.341), if that is the only binding of `Z` in the file and
//!   `Z` is used only for attributes that are not assigned to
//!   ([`module_alias`]).
//! - No file of the merge may subclass the class, give it another name or
//!   replace the method ([`Target::class_is_kept`]).
//! - For `K().f()` and `k = K()`, the defining file has no `__getattr__`.
//! - The merge has more such unpackings than the side with the new length
//!   alone, over all files: one that only moved was broken before the merge.
//!   So was one through a receiver that only now is certain ([`gained`]).
//!
//! Limits: aliases of the function or class, a call through another name of the
//! module (`Z.f()` after `Z = a`), any call through a module whose other name is
//! passed on or bound again (`wrap(Z)`, `Y = Z`), a module from `from pkg import a`
//! or imported twice (`import p.a` beside `import p.b`), a method on any other
//! receiver (`cls.f()`, `a.K().f()`, `(K()).f()`, `k = a.K()`, `k: "K"`,
//! `k: a.K`, a `K` imported under `TYPE_CHECKING`), inherited methods, classes
//! with bases and any class with a subclass in the merge, even for `K().f()`,
//! are not reported. Nor is a `k = K()` where `k` is from another scope, bound
//! twice or used other than for attributes and arguments of calls (`return k`,
//! `if k:`; for a `k` of the module, anywhere in the file). Nor is a variable with any other use (`print(r)`, `r[0]`,
//! a second assignment; for a variable of the module, the same name anywhere in
//! the file), one unpacked in another scope or outside the block that assigns
//! it, one from `r = s = f()` or `(r := f())`, `r = f()` with a later
//! `await r`, or a coroutine passed to `asyncio.run`, `gather`, `wait_for` or
//! `create_task`. Nor is `self.f()` in a nested function, a lambda or a
//! decorated method, with an annotated `self`, or in a method that uses `self`
//! other than for attributes and arguments of calls (`s = self`,
//! `return self`), nor an unpacking spelled exactly like an uncertain one that
//! the file already has (`a, b = self.f()` in another class). Files the merge
//! did not change are not seen, so neither is a subclass there that overrides
//! the method. Nor is it seen that another file replaces the function through
//! the module or its other name (`from b import Z`, then `Z.f = g`), unless
//! the side that adds the unpacking changed that file.
//!
//! Also reported (bead yonk-1lp83.413): `for x, y in f():` after the other side
//! changed the length of the tuples that `f` returns in a list or tuple
//! ([`loop_header`]). `f` is a top-level function, called in one of the ways
//! above that need no class, and not `async`. In every version each of its
//! `return`s is a literal list or tuple, not empty, of literal tuples of one
//! length, the same for all `return`s ([`item_size`]). The other rules for doubt
//! above apply. Methods, comprehensions, `r = f()` and then `for x, y in r`,
//! and a target with a star are not reported.
//!
//! The kind is [`FindingKind::ArityMismatch`], as for the number of results of
//! a Go function.

use super::arity::py_module_paths;
use super::{
    mentions, node_field, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED,
};
use crate::{EntityKind, Language};
use std::collections::BTreeMap;
use tree_sitter::Node;

/// Words of a file that may bind a name to something else at run time.
const REPLACES: [&str; 7] = [
    "setattr",
    "patch",
    "globals",
    "sys.modules",
    "__dict__",
    "vars",
    "exec",
];

/// More such words, for a method of an instance.
const REPLACES_METHOD: [&str; 3] = ["__getattribute__", "__new__", "__class__"];

/// Errors whose name around an unpacking means it may be expected to fail.
const CATCHES: [&str; 3] = ["ValueError", "Exception", "BaseException"];

/// The longest statement a message quotes, in characters.
const MAX_QUOTE: usize = 60;

/// How many stale unpackings a file gained, and the text if it is one.
type Added<'a> = (usize, Option<&'a str>);

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    for home in 0..files.len() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            check_home(files, opaque, home, side, out);
        }
    }
}

/// Report stale unpackings of the functions of `files[home]` whose number of
/// values `side` changed. Reads no tree before the text of a function shows
/// such a change.
fn check_home(
    files: &[FileAnalysis],
    opaque: &[&str],
    home: usize,
    side: MergeSide,
    out: &mut Vec<Finding>,
) {
    let Some(f) = files.get(home) else {
        return;
    };
    let (x, y) = (side.version(), side.other().version());
    if f.lang != Language::Python
        || f.src[x] == f.src[BASE]
        || f.src[MERGED] == f.src[y]
        || !(0..4).all(|v| f.tree_ok(v))
    {
        return;
    }
    for entity in f.entities[x].iter() {
        let shown = entity.name.as_str();
        let (class, name) = match (entity.kind, shown.split_once('.')) {
            (EntityKind::Function, None) => (None, shown),
            (EntityKind::Method, Some((class, name))) => (Some(class), name),
            _ => continue,
        };
        let once = |name: &str| f.defs.iter().all(|defs| defs.get(name) == Some(&1));
        let names_class = |text: &str| class.map_or(true, |class| mentions(text, class));
        // Whether the number of values, or the length of the tuples in them,
        // may have changed.
        let values = may_change(f, x, entity.kind, shown, return_sizes);
        let items = class.is_none() && may_change(f, x, entity.kind, shown, item_sizes);
        if !(values || items)
            || name.contains(['.', '/', '#'])
            || !once(shown)
            || !class.map_or(true, once)
            || !files.iter().any(|c| {
                c.lang == Language::Python
                    && c.src[y] != c.src[BASE]
                    && mentions(c.src[MERGED], name)
                    && names_class(c.src[MERGED])
            })
            || opaque.iter().any(|t| {
                (class.is_some() && names_class(t))
                    || (mentions(t, name) && REPLACES.iter().any(|word| mentions(t, word)))
            })
        {
            continue;
        }
        for (looped, may) in [(false, values), (true, items)] {
            if !may {
                continue;
            }
            let size = if looped { item_size } else { plain_tuple_size };
            let Some((old, new, is_async)) = size_change(f, x, y, class, name, size) else {
                continue;
            };
            let target = Target {
                files,
                home,
                class,
                name,
                size: old,
                is_async,
                looped,
            };
            // A loop over a coroutine is broken whatever the tuples are.
            if (looped && is_async) || (class.is_none() && target.stale(home, MERGED).is_none()) {
                continue;
            }
            let mut added = Vec::new();
            for (i, caller) in files.iter().enumerate() {
                if let Some(found) = target.added(i, x, y) {
                    added.push((caller.path, found));
                }
            }
            if added.is_empty() || target.adds_overall(x) != Some(true) || !target.class_is_kept() {
                continue;
            }
            for (path, found) in added {
                out.push(finding(
                    path,
                    (shown, name),
                    side,
                    (old, new),
                    looped,
                    found,
                ));
            }
        }
    }
}

/// Whether the text of the function or method `name` differs between base and version
/// `x` in what `read` finds in its `return`s.
fn may_change<T: PartialEq>(
    f: &FileAnalysis,
    x: usize,
    kind: EntityKind,
    name: &str,
    read: fn(&str) -> Vec<T>,
) -> bool {
    let text = |v: usize| {
        let entity = f.entities[v]
            .iter()
            .find(|e| e.kind == kind && e.name == name)?;
        f.src[v].get(entity.span.clone())
    };
    match (text(BASE), text(x)) {
        (Some(old), Some(new)) => old != new && read(old) != read(new),
        _ => false,
    }
}

/// The different numbers of values that the `return`s in `text` seem to have,
/// sorted. Read without a parse, so only a hint.
fn return_sizes(text: &str) -> Vec<usize> {
    read_returns(text, |value, sizes| {
        let (size, after) = value_size(value);
        sizes.push(size);
        after
    })
}

/// The different lengths of the tuples that the `return`s in `text` seem to
/// have inside their values, each with the number of brackets around its items,
/// sorted. Read without a parse, so only a hint.
fn item_sizes(text: &str) -> Vec<(usize, usize)> {
    read_returns(text, |value, sizes| {
        // The open brackets: whether it is a `(`, its items and commas, and
        // whether an item has started.
        let mut open: Vec<(bool, usize, bool, bool)> = Vec::new();
        let mut rest = value;
        while let Some(c) = rest.chars().next() {
            if open.is_empty() && matches!(c, '\n' | ';') {
                break;
            }
            if let Some(after) = skip_blank(rest) {
                rest = after;
                continue;
            }
            if c == ',' {
                if let Some((_, _, comma, in_item)) = open.last_mut() {
                    (*comma, *in_item) = (true, false);
                }
            } else if matches!(c, ')' | ']' | '}') {
                if let Some((true, items, true, _)) = open.pop() {
                    sizes.push((open.len() + 1, items));
                }
            } else {
                if let Some((_, items, _, in_item)) = open.last_mut() {
                    *items += usize::from(!*in_item);
                    *in_item = true;
                }
                if matches!(c, '(' | '[' | '{') {
                    open.push((c == '(', 0, false, false));
                }
            }
            rest =
                skip_string(rest).unwrap_or_else(|| rest.get(c.len_utf8()..).unwrap_or_default());
        }
        rest
    })
}

/// What `read` finds in the values of the `return`s in `text`, sorted and
/// without duplicates. `read` returns the text after the value it got.
fn read_returns<T: Ord>(
    text: &str,
    read: impl for<'a> Fn(&'a str, &mut Vec<T>) -> &'a str,
) -> Vec<T> {
    let mut found = Vec::new();
    let mut rest = text;
    let mut in_word = false;
    while let Some(c) = rest.chars().next() {
        if let Some(after) = skip_blank(rest).or_else(|| skip_string(rest)) {
            rest = after;
            in_word = false;
            continue;
        }
        let is_word = c.is_alphanumeric() || c == '_';
        if is_word && !in_word {
            if let Some(value) = rest.strip_prefix("return") {
                if !value.starts_with(|c: char| c.is_alphanumeric() || c == '_') {
                    rest = read(value, &mut found);
                    continue;
                }
            }
        }
        in_word = is_word;
        rest = rest.get(c.len_utf8()..).unwrap_or_default();
    }
    found.sort_unstable();
    found.dedup();
    found
}

/// The number of comma-separated items of the expression that `text` starts
/// with, in its outer parentheses if there is no comma outside them, and the
/// text after the statement.
fn value_size(text: &str) -> (usize, &str) {
    /// Items and commas directly inside a number of open brackets.
    #[derive(Default)]
    struct Level {
        items: usize,
        commas: usize,
        in_item: bool,
    }
    // One level for each `(` that the expression starts with, and the outside.
    let mut levels = vec![Level::default()];
    let mut depth = 0usize;
    let mut leading = true;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if depth == 0 && matches!(c, '\n' | ';') {
            break;
        }
        if let Some(after) = skip_blank(rest) {
            rest = after;
            continue;
        }
        if c == ',' {
            if let Some(level) = levels.get_mut(depth) {
                level.commas += 1;
                level.in_item = false;
            }
        } else {
            if matches!(c, ')' | ']' | '}') {
                depth = depth.saturating_sub(1);
            }
            for level in levels.iter_mut().take(depth + 1) {
                if !level.in_item {
                    level.items += 1;
                    level.in_item = true;
                }
            }
            if matches!(c, '(' | '[' | '{') {
                depth += 1;
            }
            leading &= c == '(';
            if leading {
                levels.push(Level::default());
            }
        }
        rest = skip_string(rest).unwrap_or_else(|| rest.get(c.len_utf8()..).unwrap_or_default());
    }
    let tuple = levels.iter().find(|level| level.commas > 0);
    let size = tuple.or(levels.first()).map_or(0, |level| level.items);
    (size, rest)
}

/// The text after the white space, comment or continued line end that `text`
/// starts with.
fn skip_blank(text: &str) -> Option<&str> {
    if text.starts_with('#') {
        return Some(text.find('\n').and_then(|i| text.get(i..)).unwrap_or(""));
    }
    if let Some(after) = text.strip_prefix('\\') {
        let line = after.strip_prefix('\r').unwrap_or(after);
        return Some(line.strip_prefix('\n').unwrap_or(after));
    }
    text.strip_prefix(char::is_whitespace)
}

/// The text after the string that `text` starts with, at its first quote.
fn skip_string(text: &str) -> Option<&str> {
    let quote = ["\"\"\"", "'''", "\"", "'"]
        .into_iter()
        .find(|q| text.starts_with(q))?;
    let mut rest = text.strip_prefix(quote)?;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix(quote) {
            return Some(after);
        }
        let mut chars = rest.chars();
        if chars.next() == Some('\\') {
            chars.next();
        }
        rest = chars.as_str();
    }
    Some(rest)
}

/// How many values, as `returned` reads a `return`, the function `name`, or that
/// method of `class`, returned in base and on side `y`, how many it returns on
/// side `x` and in the merge, and whether it is `async`. `None` unless both numbers are certain and differ,
/// and it is `async` in all four versions or in none.
fn size_change(
    f: &FileAnalysis,
    x: usize,
    y: usize,
    class: Option<&str>,
    name: &str,
    returned: fn(Node) -> Option<usize>,
) -> Option<(usize, usize, bool)> {
    let size = |v: usize| {
        let tree = f.tree(v)?;
        let root = tree.root_node();
        let def = match class {
            Some(class) => method_def(root, f.src[v], class, name)?,
            None => top_level_def(root, f.src[v], name)?,
        };
        Some((tuple_size(def, returned)?, is_async(def)))
    };
    let (new, now_async) = size(x)?;
    let (old, was_async) = size(BASE)?;
    let kept = new != old
        && now_async == was_async
        && (f.src[y] == f.src[BASE] || size(y) == Some((old, was_async)))
        && (f.src[MERGED] == f.src[x] || size(MERGED) == Some((new, was_async)));
    kept.then_some((old, new, was_async))
}

/// The number that `returned` reads from every `return` of the function `def`.
/// `None` if they differ, it reads none from one, or the function is a
/// generator.
fn tuple_size(def: Node, returned: fn(Node) -> Option<usize>) -> Option<usize> {
    let mut size = None;
    let mut c = def.child_by_field_name("body")?.walk();
    loop {
        let node = c.node();
        let inner = match node.kind() {
            "yield" => return None,
            "function_definition" | "class_definition" | "lambda" => false,
            "return_statement" => {
                let found = returned(node)?;
                if size.replace(found).is_some_and(|other| other != found) {
                    return None;
                }
                true // A `yield` may be in there.
            }
            _ => true,
        };
        if inner && c.goto_first_child() {
            continue;
        }
        while !c.goto_next_sibling() {
            if !c.goto_parent() {
                return size;
            }
        }
    }
}

/// Whether the function `def` is an `async def`.
fn is_async(def: Node) -> bool {
    let mut c = def.walk();
    let found = def.children(&mut c).any(|n| n.kind() == "async");
    found
}

/// The length of the tuple that `statement`, a `return`, has as its value.
fn plain_tuple_size(statement: Node) -> Option<usize> {
    let mut value = only_child(statement)?;
    while value.kind() == "parenthesized_expression" {
        value = only_child(value)?;
    }
    if !matches!(value.kind(), "expression_list" | "tuple") {
        return None;
    }
    count_unless(value, |item| {
        matches!(item, "list_splat" | "parenthesized_list_splat")
    })
}

/// The length of each tuple in the literal list or tuple that `statement`, a
/// `return`, has as its value. `None` if it is empty, or its items are not all
/// literal tuples of one length without `*`.
fn item_size(statement: Node) -> Option<usize> {
    let mut value = only_child(statement)?;
    while value.kind() == "parenthesized_expression" {
        value = only_child(value)?;
    }
    if !matches!(value.kind(), "list" | "tuple" | "expression_list") {
        return None;
    }
    let mut c = value.walk();
    let mut size = None;
    for mut item in value.named_children(&mut c).filter(|n| !n.is_extra()) {
        while item.kind() == "parenthesized_expression" {
            item = only_child(item)?;
        }
        if item.kind() != "tuple" {
            return None;
        }
        let found = count_unless(item, |part| {
            matches!(part, "list_splat" | "parenthesized_list_splat")
        })?;
        if size.replace(found).is_some_and(|other| other != found) {
            return None;
        }
    }
    size
}

/// The first named child that is not a comment.
fn only_child(node: Node) -> Option<Node> {
    let mut c = node.walk();
    let child = node.named_children(&mut c).find(|n| !n.is_extra());
    child
}

/// The number of items of a tuple or pattern; `None` if `starred` holds for
/// the kind of one, in parentheses or not.
fn count_unless(list: Node, starred: impl Fn(&str) -> bool) -> Option<usize> {
    let mut c = list.walk();
    let mut count = 0;
    for item in list.named_children(&mut c).filter(|n| !n.is_extra()) {
        let mut value = item;
        while value.kind() == "parenthesized_expression" {
            value = only_child(value)?;
        }
        if starred(value.kind()) {
            return None;
        }
        count += 1;
    }
    Some(count)
}

/// The undecorated function `name` that is a statement of the module `root`.
fn top_level_def<'t>(root: Node<'t>, src: &str, name: &str) -> Option<Node<'t>> {
    let mut c = root.walk();
    let def = root
        .named_children(&mut c)
        .find(|n| n.kind() == "function_definition" && node_field(*n, "name", src) == Some(name));
    def
}

/// The method `name` of the top-level class `class` of the module `root`.
/// `None` if a call on an instance of exactly that class may run something
/// else, as far as this file shows.
fn method_def<'t>(root: Node<'t>, src: &str, class: &str, name: &str) -> Option<Node<'t>> {
    if REPLACES
        .iter()
        .chain(&REPLACES_METHOD)
        .any(|word| mentions(src, word))
        || any_under(root, |n| n.kind() == "wildcard_import")
    {
        return None;
    }
    let mut c = root.walk();
    // A decorated one is in a `decorated_definition`.
    let owner = root
        .named_children(&mut c)
        .find(|n| n.kind() == "class_definition" && node_field(*n, "name", src) == Some(class))?;
    if let Some(bases) = owner.child_by_field_name("superclasses") {
        let mut c = bases.walk();
        let plain = bases
            .named_children(&mut c)
            .filter(|n| !n.is_extra())
            .all(|n| n.kind() == "identifier" && src.get(n.byte_range()) == Some("object"));
        if !plain {
            return None;
        }
    }
    only_method(owner, src, name)
}

/// The undecorated method `name` directly in the class `owner`. `None` if the
/// class defines it twice or another statement of its body names it.
fn only_method<'t>(owner: Node<'t>, src: &str, name: &str) -> Option<Node<'t>> {
    let body = owner.child_by_field_name("body")?;
    let mut c = body.walk();
    let mut found = None;
    for statement in body.named_children(&mut c).filter(|n| !n.is_extra()) {
        if is_string(statement) {
            continue;
        }
        if statement.kind() == "function_definition" {
            if node_field(statement, "name", src) == Some(name)
                && found.replace(statement).is_some()
            {
                return None;
            }
            continue;
        }
        // The body of another method may use this one, but not its decorators.
        let method = statement
            .child_by_field_name("definition")
            .filter(|def| def.kind() == "function_definition")
            .and_then(|def| def.child_by_field_name("parameters"));
        let end = method.map_or(statement.end_byte(), |n| n.start_byte());
        if mentions(src.get(statement.start_byte()..end)?, name) {
            return None;
        }
    }
    found
}

/// Whether `statement` is only a string, like a docstring.
fn is_string(statement: Node) -> bool {
    statement.kind() == "expression_statement"
        && statement.named_child_count() == 1
        && only_child(statement).is_some_and(|value| value.kind() == "string")
}

fn finding(
    path: Option<&str>,
    (shown, name): (&str, &str),
    side: MergeSide,
    (old, new): (usize, usize),
    looped: bool,
    (count, quote): Added,
) -> Finding {
    let values = |n: usize| if n == 1 { "value" } else { "values" };
    let tuples = if looped { "tuples of " } else { "" };
    let added = match quote {
        Some(text) => format!("`{text}`"),
        None if looped && count == 1 => format!("a loop that unpacks {old} {}", values(old)),
        None if looped => format!("{count} loops that unpack {old} {}", values(old)),
        None if count == 1 => format!("an unpacking into {old} {}", values(old)),
        None => format!("{count} unpackings into {old} {}", values(old)),
    };
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::ArityMismatch,
        symbol: name.to_string(),
        side: Some(side),
        message: format!(
            "{} made `{shown}` return {tuples}{new} {}, but {} added {added}",
            side.name(),
            values(new),
            side.other().name(),
        ),
    }
}

/// Whether a message can quote the statement `text`.
fn is_quotable(text: &str) -> bool {
    !text.contains(['\n', '\r', '`']) && text.chars().count() <= MAX_QUOTE
}

/// The unpackings of a call into the old number of values in some text.
#[derive(Default)]
struct Uses<'a> {
    /// They run the function and break with the new number.
    sure: Vec<&'a str>,
    /// `<expr>.f()` or a variable where that is not certain.
    other: Vec<&'a str>,
}

/// The `sure` unpackings that `new` has more than `old`: how many, and the
/// text of a single one. `None` if it has no more. Every unpacking of `old`
/// counts against them, as it may only have become certain, but not one that
/// is still as uncertain in `new`.
fn gained<'a>(old: &Uses<'a>, new: &Uses<'a>) -> Option<Added<'a>> {
    let mut unsure = new.other.clone();
    let mut before = old.sure.clone();
    for &text in &old.other {
        match unsure.iter().position(|&n| n == text) {
            Some(at) if !new.sure.contains(&text) => {
                unsure.swap_remove(at);
            }
            _ => before.push(text),
        }
    }
    let count = new.sure.len().checked_sub(before.len());
    let count = count.filter(|&n| n > 0)?;
    let mut left = new.sure.clone();
    for text in before {
        if let Some(at) = left.iter().position(|&n| n == text) {
            left.swap_remove(at);
        }
    }
    // More are left if the other side also reworded an old one.
    let quote = match left.as_slice() {
        [one] if is_quotable(one) => Some(*one),
        _ => None,
    };
    Some((count, quote))
}

/// Function `name`, or that method of `class`, which `files[home]` defines and
/// which returned `size` values before the merge and is an `async def` or not.
struct Target<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    home: usize,
    class: Option<&'f str>,
    name: &'f str,
    size: usize,
    is_async: bool,
    /// `size` is the length of the tuples in what it returned, which `for`
    /// loops over the call unpack.
    looped: bool,
}

/// A variable that a call of the function is assigned to.
struct Variable<'t> {
    /// The identifier that the assignment binds.
    name: Node<'t>,
    assignment: Node<'t>,
    /// Whether the assignment is a statement of its own that certainly gives
    /// the variable the plain result of the function.
    sure: bool,
}

impl<'a> Target<'_, 'a> {
    /// How many stale unpackings version `y` added to file `i` that version `x`,
    /// with the changed function, does not have, and the text of a single one.
    /// `None` if none or unknown.
    fn added(&self, i: usize, x: usize, y: usize) -> Option<Added<'a>> {
        let f = self.files.get(i)?;
        if f.src[y] == f.src[BASE] {
            return None;
        }
        let merged = self.stale(i, MERGED).filter(|uses| !uses.sure.is_empty())?;
        let added = gained(&self.stale(i, x)?, &merged)?;
        gained(&self.stale(i, BASE)?, &self.stale(i, y)?)?;
        Some(added)
    }

    /// Whether the merged files together have more stale unpackings than version
    /// `x`: one that only moved to another file was already stale there.
    /// `None` if version `x` of a file can't be read with certainty.
    fn adds_overall(&self, x: usize) -> Option<bool> {
        let (mut before, mut after) = (Uses::default(), Uses::default());
        for (i, f) in self.files.iter().enumerate() {
            if f.src[MERGED] == f.src[x] {
                continue; // The same ones in both.
            }
            let old = self.stale(i, x)?;
            before.sure.extend(old.sure);
            before.other.extend(old.other);
            // Unpackings that may be stale don't count as new ones.
            if let Some(new) = self.stale(i, MERGED) {
                after.sure.extend(new.sure);
                after.other.extend(new.other);
            }
        }
        Some(gained(&before, &after).is_some())
    }

    /// The expression with the values that `call` returns: itself, or the
    /// `await` of it in an `async def`. `None` for a coroutine that is not
    /// awaited there.
    fn result<'t>(&self, call: Node<'t>) -> Option<Node<'t>> {
        if !self.is_async {
            return Some(call);
        }
        let mut parent = call.parent()?;
        while parent.kind() == "parenthesized_expression" {
            parent = parent.parent()?;
        }
        let awaited = parent.kind() == "await" && is_async(enclosing_function(parent)?);
        awaited.then_some(parent)
    }

    /// The statement that unpacks `result` into `self.size` values, and where
    /// the text to quote for it ends.
    fn unpacked_by<'t>(&self, result: Node<'t>) -> Option<(Node<'t>, usize)> {
        if self.looped {
            loop_header(result, self.size)
        } else {
            unpacking(result, self.size).map(|n| (n, n.end_byte()))
        }
    }

    /// The variables that get `result` and may be unpacked later. None for a
    /// loop: `for x, y in r` is not followed.
    fn assigned<'t>(&self, result: Node<'t>) -> Vec<Variable<'t>> {
        if self.looped {
            Vec::new()
        } else {
            variables(result)
        }
    }

    /// The unpackings of a call into `self.size` values in version `v` of file
    /// `i`; `None` if the bare name may mean something else there.
    fn stale(&self, i: usize, v: usize) -> Option<Uses<'a>> {
        let f = self.files.get(i)?;
        let src = f.src[v];
        if f.lang != Language::Python || !mentions(src, self.name) {
            return Some(Uses::default());
        }
        let is_function = self.class.is_none();
        let mut replaces = REPLACES.iter().any(|word| mentions(src, word));
        if !f.tree_ok(v) || (replaces && is_function) {
            return None;
        }
        let tree = f.tree(v)?;
        let mut unsure = false;
        let mut defs = 0;
        let mut imports = Vec::new();
        let mut calls = Vec::new();
        let mut qualified = Vec::new();
        walk(&tree, |node| {
            if node.kind() == "wildcard_import" {
                unsure |= is_function;
                replaces = true;
            }
            if unsure
                || node.kind() != "identifier"
                || src.get(node.byte_range()) != Some(self.name)
            {
                return;
            }
            let Some(parent) = node.parent() else {
                unsure = true;
                return;
            };
            if parent.kind() == "attribute" && is_field(parent, "attribute", node) {
                // `m.load = ..` may replace the function.
                unsure = is_function && is_target(parent);
                qualified.extend(
                    parent
                        .parent()
                        .filter(|call| call.kind() == "call" && is_field(*call, "function", parent))
                        .and_then(|call| {
                            let result = self.result(call)?;
                            let unpacked = self.unpacked_by(result);
                            let assigned = self.assigned(result);
                            (unpacked.is_some() || !assigned.is_empty())
                                .then_some((call, unpacked, assigned))
                        }),
                );
                return;
            }
            if !is_function {
                return;
            }
            match parent.kind() {
                "call" => calls.push(parent),
                "argument_list" | "keyword_argument" | "decorator" | "return_statement"
                | "attribute" => {}
                "function_definition" if top_level(parent) => defs += 1,
                "dotted_name" if parent.named_child_count() == 1 => match imported_from(parent) {
                    Some(import) => imports.push(import),
                    None => unsure = true,
                },
                _ => unsure = true,
            }
        });
        if unsure {
            return None;
        }
        match (defs, imports.as_slice()) {
            (1, []) if i == self.home => {}
            (1, []) => calls.clear(), // Its own function of that name.
            (0, []) if calls.is_empty() => {}
            (0, [(module, statement)]) if i != self.home => {
                if self.reaches(f, v, *module)? {
                    // Elsewhere the name is a builtin, or not defined.
                    let scope = binding_scope(*statement)?.byte_range();
                    calls.retain(|call| scope.contains(&call.start_byte()));
                } else {
                    calls.clear();
                }
            }
            _ => return None,
        }
        let mut uses = Uses::default();
        let mut assigned = Vec::new();
        for result in calls.into_iter().filter_map(|call| self.result(call)) {
            let unpacked = self.unpacked_by(result);
            if let Some((n, end)) = unpacked.filter(|&(n, _)| !guarded(n, src)) {
                uses.sure.push(src.get(n.start_byte()..end)?);
            }
            assigned.extend(self.assigned(result));
        }
        let root = tree.root_node();
        if !qualified.is_empty() {
            let modules = match self.class {
                None => self.modules(i, v, root),
                Some(_) => Vec::new(),
            };
            let class = self
                .class
                .filter(|class| !replaces && self.class_is_known(i, v, root, class));
            let plain = self
                .files
                .get(self.home)
                .is_some_and(|home| !mentions(home.src[v], "__getattr__"));
            for (call, unpacked, names) in qualified {
                let object = call
                    .child_by_field_name("function")
                    .and_then(|function| function.child_by_field_name("object"));
                let proven = object.is_some_and(|object| match class {
                    Some(class) => {
                        is_instance(object, src, class)
                            || is_self(object, src, class)
                            || (plain
                                && (is_new(object, src, class) || is_new_local(object, src, class)))
                    }
                    None => dotted(object, src).is_some_and(|names| modules.contains(&names)),
                });
                if let Some((statement, end)) = unpacked {
                    let text = src.get(statement.start_byte()..end)?;
                    if proven && !guarded(statement, src) {
                        uses.sure.push(text);
                    } else {
                        uses.other.push(text);
                    }
                }
                assigned.extend(names.into_iter().map(|variable| Variable {
                    sure: variable.sure && proven,
                    ..variable
                }));
            }
        }
        if !assigned.is_empty() {
            self.unpacked_variables(root, src, &assigned, &mut uses)?;
        }
        Some(uses)
    }

    /// Add the unpackings of the variables `assigned` in the module `root` to
    /// `uses`, and as uncertain those of other variables with their names.
    fn unpacked_variables(
        &self,
        root: Node,
        src: &'a str,
        assigned: &[Variable],
        uses: &mut Uses<'a>,
    ) -> Option<()> {
        // Every identifier with one of the names, in the order of the text.
        let mut named: BTreeMap<&str, Vec<Node>> = BTreeMap::new();
        for variable in assigned {
            named
                .entry(src.get(variable.name.byte_range())?)
                .or_default();
        }
        any_under(root, |n| {
            if n.kind() == "identifier" && !is_label(n) {
                if let Some(nodes) = src.get(n.byte_range()).and_then(|t| named.get_mut(t)) {
                    nodes.push(n);
                }
            }
            false
        });
        // The scopes in which all unpackings of a name are accounted for.
        let mut settled = Vec::new();
        for variable in assigned.iter().filter(|variable| variable.sure) {
            let name = src.get(variable.name.byte_range())?;
            let nodes = named.get(name)?;
            if let Some((scope, first)) = certain_unpacking(variable, nodes, self.size, src) {
                uses.sure.push(src.get(first.byte_range())?);
                settled.push((name, scope.byte_range()));
            }
        }
        for (name, nodes) in &named {
            for node in nodes {
                let Some(statement) = unpacking(*node, self.size) else {
                    continue;
                };
                let is_settled = settled
                    .iter()
                    .any(|(other, scope)| other == name && scope.contains(&node.start_byte()));
                if !is_settled {
                    uses.other.push(src.get(statement.byte_range())?);
                }
            }
        }
        Some(())
    }

    /// The names (`["p", "a"]` for `p.a`) that certainly mean the defining
    /// module in all of file `i`, whose version `v` has the tree `root`.
    fn modules(&self, i: usize, v: usize, root: Node) -> Vec<Vec<&'a str>> {
        let Some(f) = self.files.get(i).filter(|_| i != self.home) else {
            return Vec::new();
        };
        let src = f.src[v];
        // Each with the identifier that the import binds.
        let mut found = Vec::new();
        let mut c = root.walk();
        for statement in root.named_children(&mut c) {
            if statement.kind() != "import_statement" {
                continue;
            }
            let mut c = statement.walk();
            for name in statement.children_by_field_name("name", &mut c) {
                let alias = name.child_by_field_name("alias");
                let module = name.child_by_field_name("name").unwrap_or(name);
                let mut c = module.walk();
                let parts: Vec<Node> = module
                    .named_children(&mut c)
                    .filter(|n| !n.is_extra())
                    .collect();
                let read = |nodes: &[Node]| -> Option<Vec<&'a str>> {
                    nodes.iter().map(|n| src.get(n.byte_range())).collect()
                };
                let (Some(path), Some(names), Some(binds)) = (
                    read(&parts),
                    alias.map_or_else(|| read(&parts), |alias| read(&[alias])),
                    alias.or(parts.first().copied()),
                ) else {
                    continue;
                };
                // `p/__init__.py` may bind the `a` of `import p.a` to
                // something else.
                let hidden = self.files.iter().enumerate().any(|(j, m)| {
                    j != self.home
                        && m.path.and_then(|p| p.rsplit('/').next()) == Some("__init__.py")
                        && path.iter().skip(1).any(|part| mentions(m.src[v], part))
                });
                if !hidden && self.reaches(f, v, module) == Some(true) {
                    found.push((names, binds.id()));
                }
            }
        }
        if !found.is_empty() {
            // Each `Z` of a `Z = a`, with the `a`.
            let mut others = Vec::new();
            any_under(root, |n| {
                if n.kind() == "identifier" {
                    let text = src.get(n.byte_range());
                    found.retain(|(names, binds)| {
                        let first = names.first().copied();
                        if first != text || *binds == n.id() || keeps_module(n) {
                            return true;
                        }
                        let other = module_alias(n);
                        others.extend(other.map(|other| (other, first)));
                        other.is_some()
                    });
                }
                found.is_empty()
            });
            if !others.is_empty() && !found.is_empty() {
                any_under(root, |n| {
                    if n.kind() == "identifier" && !keeps_module(n) {
                        let text = src.get(n.byte_range());
                        for (other, first) in &others {
                            if other.id() != n.id() && src.get(other.byte_range()) == text {
                                found.retain(|(names, _)| names.first().copied() != *first);
                            }
                        }
                    }
                    found.is_empty()
                });
            }
        }
        found.into_iter().map(|(names, _)| names).collect()
    }

    /// Whether the name `class` certainly means the class in all of file `i`,
    /// whose version `v` has the tree `root`.
    fn class_is_known(&self, i: usize, v: usize, root: Node, class: &str) -> bool {
        let Some(f) = self.files.get(i) else {
            return false;
        };
        let src = f.src[v];
        if REPLACES_METHOD.iter().any(|word| mentions(src, word)) {
            return false;
        }
        let mut defs = 0;
        let mut imports = Vec::new();
        let unsure = any_under(root, |n| {
            if n.kind() != "identifier" || src.get(n.byte_range()) != Some(class) {
                return false;
            }
            match class_use(n) {
                ClassUse::Definition => defs += 1,
                ClassUse::Import(module, statement) => imports.push((module, statement)),
                ClassUse::Harmless => {}
                ClassUse::Other => return true,
            }
            false
        });
        !unsure
            && match (defs, imports.as_slice()) {
                (1, []) => i == self.home,
                (0, [(module, statement)]) => {
                    i != self.home
                        && statement.parent().is_some_and(|p| p.kind() == "module")
                        && self.reaches(f, v, *module) == Some(true)
                }
                _ => false,
            }
    }

    /// Whether no merged file may subclass the class, give it another name or
    /// replace the method. Always for a function.
    fn class_is_kept(&self) -> bool {
        let Some(class) = self.class else {
            return true;
        };
        self.files.iter().all(|f| {
            let src = f.src[MERGED];
            let (names_class, names_method) = (mentions(src, class), mentions(src, self.name));
            if f.lang != Language::Python || !(names_class || names_method) {
                return true;
            }
            let replaces = names_class
                && names_method
                && REPLACES
                    .iter()
                    .chain(&REPLACES_METHOD)
                    .any(|word| mentions(src, word));
            if replaces || !f.tree_ok(MERGED) {
                return false;
            }
            let Some(tree) = f.tree(MERGED) else {
                return false;
            };
            !any_under(tree.root_node(), |n| {
                if n.kind() != "identifier" {
                    return false;
                }
                let text = src.get(n.byte_range());
                let replaced = text == Some(self.name)
                    && n.parent().is_some_and(|p| {
                        p.kind() == "attribute" && is_field(p, "attribute", n) && is_target(p)
                    });
                replaced || (text == Some(class) && matches!(class_use(n), ClassUse::Other))
            })
        })
    }

    /// Whether `module`, the name of a module that `f` imports, is the
    /// defining file in version `v`. `None` if that depends on the directory
    /// Python runs in, or more than one file of the merge may be meant.
    fn reaches(&self, f: &FileAnalysis, v: usize, module: Node) -> Option<bool> {
        let paths = py_module_paths(module, f.path?, f.src[v])?;
        let absolute = module.kind() == "dotted_name";
        let mut found = None;
        for (i, m) in self.files.iter().enumerate() {
            let Some(path) = m.path else {
                continue;
            };
            if m.lang != Language::Python || m.src[v].is_empty() {
                continue;
            }
            let exact = paths.iter().any(|p| p == path);
            let below = |p: &String| {
                path.strip_suffix(p.as_str())
                    .is_some_and(|dir| dir.ends_with('/'))
            };
            if !exact && !(absolute && paths.iter().any(below)) {
                continue;
            }
            if found.replace((i, exact)).is_some() {
                return None;
            }
        }
        match found {
            Some((i, exact)) if i == self.home => exact.then_some(true),
            _ => Some(false),
        }
    }
}

/// What an identifier spelled like a class does with it.
enum ClassUse<'t> {
    /// The name of a top-level class.
    Definition,
    /// `from M import K`: the module and the statement.
    Import(Node<'t>, Node<'t>),
    /// An annotation, or the callee of a call.
    Harmless,
    /// May subclass it, give it another name or be another binding.
    Other,
}

/// What `name`, an `identifier` spelled like a class, does, also in `a.K`.
fn class_use(name: Node) -> ClassUse {
    let Some(parent) = name.parent() else {
        return ClassUse::Other;
    };
    let mut at = name;
    match parent.kind() {
        "class_definition" if is_field(parent, "name", name) && top_level(parent) => {
            return ClassUse::Definition;
        }
        "dotted_name" if parent.named_child_count() == 1 => {
            return match imported_from(parent) {
                Some((module, statement)) => ClassUse::Import(module, statement),
                None => ClassUse::Other,
            };
        }
        "attribute" if is_field(parent, "attribute", name) => at = parent,
        _ => {}
    }
    let called = at
        .parent()
        .is_some_and(|p| p.kind() == "call" && is_field(p, "function", at));
    if called || is_annotation(at) {
        ClassUse::Harmless
    } else {
        ClassUse::Other
    }
}

/// Whether `node` is an annotation or a part of one: `K`, `K | None`,
/// `list[K]`.
fn is_annotation(node: Node) -> bool {
    let mut at = node;
    while let Some(parent) = at.parent() {
        match parent.kind() {
            "type" | "union_type" | "generic_type" | "type_parameter" | "subscript"
            | "binary_operator" | "list" | "tuple" => at = parent,
            "typed_parameter" | "typed_default_parameter" | "assignment" => {
                return is_field(parent, "type", at);
            }
            // Not `def g[K]`, which binds the name.
            "function_definition" => return is_field(parent, "return_type", at),
            _ => return false,
        }
    }
    false
}

/// Whether `object`, the receiver of a call, is a parameter of the function
/// around it that is annotated with exactly `class` and keeps its value.
fn is_instance(object: Node, src: &str, class: &str) -> bool {
    if object.kind() != "identifier" {
        return false;
    }
    let name = src.get(object.byte_range());
    let Some(function) = enclosing_function(object) else {
        return false;
    };
    let Some(parameters) = function.child_by_field_name("parameters") else {
        return false;
    };
    let mut c = parameters.walk();
    let parameter = parameters.named_children(&mut c).find_map(|p| {
        let binds = match p.kind() {
            "typed_parameter" => only_child(p)?,
            "typed_default_parameter" => p.child_by_field_name("name")?,
            _ => return None,
        };
        let annotation = only_child(p.child_by_field_name("type")?)?;
        let exact = binds.kind() == "identifier"
            && src.get(binds.byte_range()) == name
            && annotation.kind() == "identifier"
            && src.get(annotation.byte_range()) == Some(class);
        exact.then_some(binds)
    });
    parameter.is_some_and(|parameter| is_kept(function, parameter, src))
}

/// Whether `node` is `K(..)`, a new instance of `class` by its bare name.
fn is_new(node: Node, src: &str, class: &str) -> bool {
    node.kind() == "call"
        && node.child_by_field_name("function").is_some_and(|callee| {
            callee.kind() == "identifier" && src.get(callee.byte_range()) == Some(class)
        })
}

/// Whether `object`, the receiver of a call, is a variable that certainly has
/// the new instance of a `k = K()` before it: the only binding of the name in
/// its function or module, which also gives the value no other name.
fn is_new_local(object: Node, src: &str, class: &str) -> bool {
    new_binding(object, src).is_some_and(|(statement, value)| {
        is_new(value, src, class)
            && statement.end_byte() <= object.start_byte()
            && statement
                .parent()
                .is_some_and(|block| object.end_byte() <= block.end_byte())
    })
}

/// The statement `k = <value>` that alone binds the variable `object` in its
/// function or module, and the value. `None` if another use there may bind it,
/// or is neither for an attribute nor an argument of a call.
fn new_binding<'t>(object: Node<'t>, src: &str) -> Option<(Node<'t>, Node<'t>)> {
    if object.kind() != "identifier" {
        return None;
    }
    let name = src.get(object.byte_range())?;
    let mut binding = None;
    let twice = any_under(scope_of(object)?, |n| {
        n.kind() == "identifier"
            && src.get(n.byte_range()) == Some(name)
            && !keeps_value(n)
            && binding.replace(n).is_some()
    });
    let binding = binding.filter(|_| !twice)?;
    let assignment = binding.parent().filter(|p| p.kind() == "assignment")?;
    // Not `j = k = K()`.
    let statement = assignment
        .parent()
        .filter(|p| p.kind() == "expression_statement")?;
    let value = assignment.child_by_field_name("right")?;
    is_field(assignment, "left", binding).then_some((statement, value))
}

/// Whether `object`, the receiver of a call, is the first parameter of an
/// undecorated method directly in the top-level class `class`, and keeps its
/// value: `self`, whatever its name.
fn is_self(object: Node, src: &str, class: &str) -> bool {
    self_parameter(object, src, class).is_some_and(|(method, first)| is_kept(method, first, src))
}

/// The method around `object` and its first parameter, if [`is_self`] may hold:
/// all but that the parameter keeps its value.
fn self_parameter<'t>(object: Node<'t>, src: &str, class: &str) -> Option<(Node<'t>, Node<'t>)> {
    if object.kind() != "identifier" {
        return None;
    }
    let method = enclosing_function(object)?;
    // A decorated one is in a `decorated_definition`.
    let owner = method.parent().filter(|p| p.kind() == "block")?.parent()?;
    let in_class = owner.kind() == "class_definition"
        && node_field(owner, "name", src) == Some(class)
        && owner.parent().is_some_and(|p| p.kind() == "module");
    let name = node_field(method, "name", src)?;
    // Python passes the class to these two without a decorator.
    if !in_class
        || matches!(name, "__init_subclass__" | "__class_getitem__")
        || only_method(owner, src, name)?.id() != method.id()
    {
        return None;
    }
    let first = only_child(method.child_by_field_name("parameters")?)?;
    let same =
        first.kind() == "identifier" && src.get(first.byte_range()) == src.get(object.byte_range());
    same.then_some((method, first))
}

/// The function whose body `node` is in, with no lambda or class between them.
fn enclosing_function(node: Node) -> Option<Node> {
    scope_of(node).filter(|scope| scope.kind() == "function_definition")
}

/// The function whose body `node` is in, or else the module. `None` if there is
/// a lambda or class between them.
fn scope_of(node: Node) -> Option<Node> {
    let mut at = node;
    loop {
        let parent = at.parent()?;
        match parent.kind() {
            "lambda" | "class_definition" => return None,
            "function_definition" => return is_field(parent, "body", at).then_some(parent),
            "module" => return Some(parent),
            _ => at = parent,
        }
    }
}

/// Whether `parameter`, the name that a parameter of `function` binds, keeps
/// its value and gets no other name in all of `function`.
fn is_kept(function: Node, parameter: Node, src: &str) -> bool {
    let name = src.get(parameter.byte_range());
    !any_under(function, |n| {
        n.kind() == "identifier"
            && src.get(n.byte_range()) == name
            && n.id() != parameter.id()
            && !keeps_value(n)
    })
}

/// Whether `name`, an `identifier` spelled like a parameter, is the object or
/// name of an attribute, an argument of a call or the name of one.
fn keeps_value(name: Node) -> bool {
    let is_call = |arguments: Option<Node>| {
        arguments
            .and_then(|a| a.parent())
            .is_some_and(|p| p.kind() == "call")
    };
    name.parent().is_some_and(|p| match p.kind() {
        "attribute" => true,
        "argument_list" => is_call(Some(p)),
        "keyword_argument" => is_call(p.parent()),
        _ => false,
    })
}

/// Whether `name`, an `identifier` spelled like an imported module, neither
/// binds that name nor passes the module on.
fn keeps_module(name: Node) -> bool {
    let Some(parent) = name.parent() else {
        return false;
    };
    match parent.kind() {
        "attribute" => is_field(parent, "attribute", name) || !is_target(parent),
        "keyword_argument" => is_field(parent, "name", name),
        "dotted_name" => parent.parent().is_some_and(|p| match p.kind() {
            // `from .a import j`, `from z import a as j`, `import a as j`.
            "relative_import" | "aliased_import" => true,
            "import_from_statement" => is_field(p, "module_name", parent),
            // `import z.a` binds `z`.
            "import_statement" => only_child(parent).is_some_and(|first| first.id() != name.id()),
            _ => false,
        }),
        _ => false,
    }
}

/// The `Z` of a statement `Z = a` in a function or the module, where `name` is
/// the `a`, an imported module.
fn module_alias(name: Node) -> Option<Node> {
    let assignment = name.parent().filter(|p| p.kind() == "assignment")?;
    let left = assignment.child_by_field_name("left")?;
    // Not `Z = Y = a`, and not in a class, where it makes an attribute.
    let plain = is_field(assignment, "right", name)
        && left.kind() == "identifier"
        && assignment.parent()?.kind() == "expression_statement"
        && scope_of(assignment).is_some();
    plain.then_some(left)
}

/// The names of `a.b.c`; `None` for any other expression.
fn dotted<'a>(node: Node, src: &'a str) -> Option<Vec<&'a str>> {
    let mut names = Vec::new();
    let mut at = node;
    while at.kind() == "attribute" {
        names.push(node_field(at, "attribute", src)?);
        at = at.child_by_field_name("object")?;
    }
    if at.kind() != "identifier" {
        return None;
    }
    names.push(src.get(at.byte_range())?);
    names.reverse();
    Some(names)
}

/// Whether `found` holds for `node` or a node under it.
fn any_under<'t>(node: Node<'t>, mut found: impl FnMut(Node<'t>) -> bool) -> bool {
    let mut c = node.walk();
    loop {
        if found(c.node()) {
            return true;
        }
        if c.goto_first_child() {
            continue;
        }
        while !c.goto_next_sibling() {
            if !c.goto_parent() {
                return false;
            }
        }
    }
}

/// The assignment that unpacks the result of `call` into exactly `size`
/// targets.
fn unpacking(call: Node, size: usize) -> Option<Node> {
    let mut node = call;
    let mut parent = node.parent()?;
    while parent.kind() == "parenthesized_expression" {
        node = parent;
        parent = node.parent()?;
    }
    if parent.kind() != "assignment" || !is_field(parent, "right", node) {
        return None;
    }
    let left = parent.child_by_field_name("left")?;
    let is_pattern = matches!(
        left.kind(),
        "pattern_list" | "tuple_pattern" | "list_pattern"
    );
    let targets = count_unless(left, |item| item == "list_splat_pattern")?;
    (is_pattern && targets == size).then_some(parent)
}

/// The `for` statement over the result of `call` whose target has exactly `size`
/// items, none of them starred, and where its header ends before the `:`.
fn loop_header(call: Node, size: usize) -> Option<(Node, usize)> {
    let mut node = call;
    let mut parent = node.parent()?;
    while parent.kind() == "parenthesized_expression" {
        node = parent;
        parent = node.parent()?;
    }
    if parent.kind() != "for_statement" || !is_field(parent, "right", node) || is_async(parent) {
        return None;
    }
    let left = parent.child_by_field_name("left")?;
    let is_pattern = matches!(
        left.kind(),
        "pattern_list" | "tuple_pattern" | "list_pattern"
    );
    let targets = count_unless(left, |item| item == "list_splat_pattern")?;
    (is_pattern && targets == size).then_some((parent, node.end_byte()))
}

/// The variables that get the value of `result`: `r` in `r = f()`, and with
/// `sure` unset also in `r = s = f()`, `(r := f())` and `r = f() or d`. Those
/// may already be unpacked before a side makes them plain.
fn variables(result: Node) -> Vec<Variable> {
    let mut found = Vec::new();
    let mut plain = true;
    let mut at = result;
    while let Some(parent) = at.parent() {
        let binds = match parent.kind() {
            "parenthesized_expression" => None,
            "boolean_operator" | "conditional_expression" => {
                plain = false;
                None
            }
            "assignment" if is_field(parent, "right", at) => parent.child_by_field_name("left"),
            "named_expression" if is_field(parent, "value", at) => {
                plain = false;
                parent.child_by_field_name("name")
            }
            _ => break,
        };
        if let Some(name) = binds {
            if name.kind() == "identifier" {
                let is_statement = parent
                    .parent()
                    .is_some_and(|p| p.kind() == "expression_statement");
                found.push(Variable {
                    name,
                    assignment: parent,
                    sure: plain && is_statement,
                });
            }
            plain = false;
        }
        at = parent;
    }
    found
}

/// The scope of `variable` and the first of its unpackings, if it certainly
/// still has the result of the function there. `nodes` are all identifiers
/// with its name, in the order of the text. Any use in the scope but an
/// unpacking into `size` targets that must follow the assignment is a doubt:
/// it may change the variable, or look at its length.
fn certain_unpacking<'t>(
    variable: &Variable<'t>,
    nodes: &[Node<'t>],
    size: usize,
    src: &str,
) -> Option<(Node<'t>, Node<'t>)> {
    let scope = scope_of(variable.assignment)?;
    let block = variable.assignment.parent()?.parent()?;
    let start = nodes.partition_point(|n| n.start_byte() < scope.start_byte());
    let mut first = None;
    for &node in nodes.get(start..)? {
        if node.start_byte() >= scope.end_byte() {
            break;
        }
        if node.id() == variable.name.id() {
            continue;
        }
        let statement = unpacking(node, size)?;
        let follows = statement.start_byte() >= variable.assignment.end_byte()
            && statement.end_byte() <= block.end_byte()
            && scope_of(statement).is_some_and(|other| other.id() == scope.id());
        if !follows || guarded(statement, src) {
            return None;
        }
        first = first.or(Some(statement));
    }
    Some((scope, first?))
}

/// Whether the identifier `name` is only the name of an attribute (`x.r`) or
/// of a keyword argument (`g(r=1)`), and no variable.
fn is_label(name: Node) -> bool {
    name.parent().is_some_and(|p| match p.kind() {
        "attribute" => is_field(p, "attribute", name),
        "keyword_argument" => is_field(p, "name", name),
        _ => false,
    })
}

fn is_field(parent: Node, field: &str, node: Node) -> bool {
    parent
        .child_by_field_name(field)
        .is_some_and(|n| n.id() == node.id())
}

/// Whether a statement assigns to `node` or deletes it.
fn is_target(node: Node) -> bool {
    let mut at = node;
    while let Some(parent) = at.parent() {
        match parent.kind() {
            "pattern_list"
            | "tuple_pattern"
            | "list_pattern"
            | "list_splat_pattern"
            | "expression_list"
            | "tuple"
            | "list"
            | "parenthesized_expression" => at = parent,
            "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => {
                return is_field(parent, "left", at);
            }
            "delete_statement" | "as_pattern_target" => return true,
            _ => return false,
        }
    }
    false
}

/// Whether a `function_definition` or `class_definition` is a statement of the module itself.
fn top_level(def: Node) -> bool {
    let parent = match def.parent() {
        Some(p) if p.kind() == "decorated_definition" => p.parent(),
        p => p,
    };
    parent.is_some_and(|p| p.kind() == "module")
}

/// The module of the `from M import name` that `name`, a `dotted_name`, is
/// imported by without an alias, and that statement.
fn imported_from(name: Node) -> Option<(Node, Node)> {
    let statement = name
        .parent()
        .filter(|s| s.kind() == "import_from_statement")?;
    let module = statement.child_by_field_name("module_name")?;
    (module.id() != name.id()).then_some((module, statement))
}

/// The module or function body where the import `statement` certainly binds
/// its names. `None` if it is in a class, or under an `if`, a `try` or the
/// like.
fn binding_scope(statement: Node) -> Option<Node> {
    let scope = statement.parent()?;
    let whole = scope.kind() == "module"
        || (scope.kind() == "block" && scope.parent()?.kind() == "function_definition");
    whole.then_some(scope)
}

/// Whether `statement` is in a `try` or `with` statement that may expect the
/// error an unpacking into the wrong number of targets raises.
fn guarded(statement: Node, src: &str) -> bool {
    std::iter::successors(statement.parent(), |n| n.parent()).any(|n| {
        if !matches!(n.kind(), "try_statement" | "with_statement") {
            return false;
        }
        let mut c = n.walk();
        let bare = n
            .named_children(&mut c)
            .any(|part| part.kind() == "except_clause" && node_field(part, "value", src).is_none());
        bare || src.get(n.byte_range()).map_or(true, |text| {
            CATCHES.iter().any(|error| mentions(text, error))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::super::{analyze, reparsed};
    use super::*;

    /// The findings, and the most source bytes parsed again at once: 0 if no
    /// tree was asked for, as none is kept.
    fn run_without_trees(files: [(&'static str, [&'static str; 4]); 2]) -> (usize, usize) {
        let files = files.map(|(path, src)| {
            let mut f = analyze(Language::Python, Some(path), src).unwrap();
            f.trees = Default::default();
            f.reparse = true;
            f
        });
        let mut out = Vec::new();
        let peak = reparsed::peak_of(|| run(&files, &[], &mut out));
        (out.len(), peak)
    }

    #[test]
    fn no_tree_is_read_unless_a_function_returns_another_number_of_values() {
        const TWO: &str = "def f():\n    return 1, 2\n";
        const THREE: &str = "def f():\n    return 1, 2, 3\n";
        const EDITED: &str = "def f():\n    g()  # return 1, 2, 3\n    return 1, 2\n";
        const OTHER: &str = "def f():\n    return 3, 4\n";
        const NEW: &str = "def f():\n    return 1, 2\n\n\ndef g():\n    return 1, 2, 3\n";
        const UNTYPED: &str = "def g(k):\n    x, y = k.f()\n";
        const USE: &str = "from a import f\n\nx, y = f()\n";
        let caller = ("b.py", ["", "", USE, USE]);
        for a in [
            [TWO, TWO, TWO, TWO],
            [TWO, EDITED, TWO, EDITED],
            [TWO, OTHER, TWO, OTHER],
            [TWO, NEW, TWO, NEW],
        ] {
            assert_eq!(run_without_trees([("a.py", a), caller]), (0, 0), "{a:?}");
        }
        const K_TWO: &str = "class K:\n    def f(self):\n        return 1, 2\n";
        const K_THREE: &str = "class K:\n    def f(self):\n        return 1, 2, 3\n";
        const K_OTHER: &str = "class K:\n    def f(self):\n        return 3, 4\n";
        const K_USE: &str = "from a import K\n\ndef g(k: K):\n    x, y = k.f()\n";
        let same_size = ("a.py", [K_TWO, K_OTHER, K_TWO, K_OTHER]);
        let k_changed = ("a.py", [K_TWO, K_THREE, K_TWO, K_THREE]);
        let k_caller = ("b.py", ["", "", K_USE, K_USE]);
        for files in [
            [same_size, k_caller],
            [k_changed, ("b.py", [K_USE; 4])],
            // The class is not named beside the method.
            [k_changed, ("b.py", ["", "", UNTYPED, UNTYPED])],
        ] {
            assert_eq!(run_without_trees(files), (0, 0), "{files:?}");
        }
        // The other side adds `self.f()` beside the edited method.
        const K_SELF: &str = "\n    def g(self):\n        a, b = self.f()\n";
        let with_self =
            |f: &str| -> &'static str { Box::leak(format!("{f}{K_SELF}").into_boxed_str()) };
        let unused = ("b.py", [""; 4]);
        let same_size = (
            "a.py",
            [K_TWO, K_OTHER, with_self(K_TWO), with_self(K_OTHER)],
        );
        assert_eq!(run_without_trees([same_size, unused]), (0, 0));
        let k_changed_here = (
            "a.py",
            [K_TWO, K_THREE, with_self(K_TWO), with_self(K_THREE)],
        );
        assert_eq!(run_without_trees([k_changed_here, unused]).0, 1);

        let (found, peak) = run_without_trees([k_changed, k_caller]);
        assert_eq!((found, peak), (1, K_USE.len().max(K_THREE.len())));
        // Nobody added a use.
        let changed = ("a.py", [TWO, THREE, TWO, THREE]);
        let old = ("b.py", [USE, USE, USE, USE]);
        assert_eq!(run_without_trees([changed, old]), (0, 0));

        // Through a variable, and awaited.
        const VARIABLE: &str = "from a import f\n\nr = f()\nx, y = r\n";
        const AWAIT: &str = "from a import f\n\nasync def g():\n    x, y = await f()\n";
        const A_TWO: &str = "async def f():\n    return 1, 2\n";
        const A_THREE: &str = "async def f():\n    return 1, 2, 3\n";
        const A_OTHER: &str = "async def f():\n    return 3, 4\n";
        const K_NEW: &str = "from a import K\n\ndef g():\n    x, y = K().f()\n";
        const K_LOCAL: &str = "from a import K\n\ndef g():\n    k = K()\n    x, y = k.f()\n";
        const MODULE: &str = "import a\n\nZ = a\n\n\ndef g():\n    r = a.f()\n    x, y = r\n";
        for (use_, two, three, other) in [
            (K_NEW, K_TWO, K_THREE, K_OTHER),
            (K_LOCAL, K_TWO, K_THREE, K_OTHER),
            (VARIABLE, TWO, THREE, OTHER),
            (AWAIT, A_TWO, A_THREE, A_OTHER),
            (MODULE, TWO, THREE, OTHER),
        ] {
            let caller = ("b.py", ["", "", use_, use_]);
            let same_size = ("a.py", [two, other, two, other]);
            assert_eq!(run_without_trees([same_size, caller]), (0, 0), "{use_}");
            let changed = ("a.py", [two, three, two, three]);
            let old = ("b.py", [use_; 4]);
            assert_eq!(run_without_trees([changed, old]), (0, 0), "{use_}");
            assert_eq!(run_without_trees([changed, caller]).0, 1, "{use_}");
        }

        let (found, peak) = run_without_trees([changed, caller]);
        assert_eq!(found, 1);
        // One tree at a time, and the count above does see a parse.
        assert_eq!(peak, USE.len().max(THREE.len()));
    }

    #[test]
    fn return_sizes_are_read_from_the_text() {
        for (text, sizes) in [
            ("return", &[0][..]),
            ("return x", &[1]),
            ("return 1, 2", &[2]),
            ("return 1, 2,", &[2]),
            ("return (1, 2,)", &[2]),
            ("return((1, 2, 3))", &[3]),
            ("return ((1, 2), 3)", &[2]),
            ("return (1, 2), 3, 4", &[3]),
            ("return (1), 2", &[2]),
            ("return g(1, 2, 3), [1, 2, 3]", &[2]),
            ("return g(1, 2, 3)", &[1]),
            ("return (  # a, b\n    1,\n    2,  # c, d\n)", &[2]),
            ("return 1, \\\n    2, 3", &[3]),
            ("return 1, \\\r\n    2, 3\r\n", &[3]),
            ("return 1, 2; g(3, 4)", &[2]),
            ("return 1, 2\nreturn 1, 2, 3\nreturn 1, 2", &[2, 3]),
            ("return ',', \"a\\\",\", 1", &[3]),
            ("return '''a,\n', b''', 1", &[2]),
            ("# return 1, 2\n'return 1'\n\"\"\"\nreturn 1\n\"\"\"", &[]),
            ("returns = 1, 2\nno_return, x = 1\nreturné = 1", &[]),
            ("return größe, 'é'", &[2]),
            ("return )]}, 1", &[2]),
            ("return (1, 'open", &[2]),
            ("return 1, \\", &[1]),
        ] {
            assert_eq!(return_sizes(text), sizes, "{text}");
        }
    }
}
