//! A Python unpacking with the old number of values that one side adds after
//! the other side changed how many values the function returns (bead
//! yonk-rgukv): `x, y = f()` with an `f` that now returns three. The call is
//! in the file that defines the function or in one that imports it with
//! `from M import name`.
//!
//! A finding here can make the merge driver refuse a clean merge, so every
//! doubt means no finding:
//!
//! - The function is top-level, undecorated, defined once, not `async` and no
//!   generator. In every version all its `return`s are plain tuples of one
//!   length, without `*` ([`tuple_size`]).
//! - The call is the whole right side of an assignment to exactly the old
//!   number of targets, none of them starred ([`unpacking`]).
//! - No `try` or `with` around it may expect the `ValueError` ([`guarded`]).
//! - The name has no other meaning in the calling file or the defining one,
//!   and neither may replace it at run time ([`REPLACES`]).
//! - The import is a statement of the module, or of the body of the function
//!   the call is in, and can only mean the defining file ([`Target::reaches`]).
//! - The merge has more such unpackings than the side with the new length
//!   alone, over all files: one that only moved was broken before the merge.
//!
//! Limits: methods, aliases, calls through a module (`a.f()`), `await f()`
//! and results used through a variable are not reported. Files the merge did
//! not change are not seen.
//!
//! The kind is [`FindingKind::ArityMismatch`], as for the number of results of
//! a Go function.

use super::arity::py_module_paths;
use super::{
    mentions, node_field, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED,
};
use crate::{EntityKind, Language};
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
        let name = entity.name.as_str();
        if entity.kind != EntityKind::Function
            || name.contains(['.', '/', '#'])
            || !f.defs.iter().all(|defs| defs.get(name) == Some(&1))
            || !may_change_size(f, x, name)
            || !files.iter().any(|c| {
                c.lang == Language::Python
                    && c.src[y] != c.src[BASE]
                    && mentions(c.src[MERGED], name)
            })
            || opaque
                .iter()
                .any(|t| mentions(t, name) && REPLACES.iter().any(|word| mentions(t, word)))
        {
            continue;
        }
        let Some((old, new)) = size_change(f, x, y, name) else {
            continue;
        };
        let target = Target {
            files,
            home,
            name,
            size: old,
        };
        if target.stale(home, MERGED).is_none() {
            continue;
        }
        let mut added = Vec::new();
        for (i, caller) in files.iter().enumerate() {
            if let Some(found) = target.added(i, x, y) {
                added.push((caller.path, found));
            }
        }
        if added.is_empty() || target.adds_overall(x) != Some(true) {
            continue;
        }
        for (path, found) in added {
            out.push(finding(path, name, side, (old, new), found));
        }
    }
}

/// Whether the text of the function `name` differs between base and version
/// `x` in how many values its `return`s seem to have.
fn may_change_size(f: &FileAnalysis, x: usize, name: &str) -> bool {
    let text = |v: usize| {
        let entity = f.entities[v]
            .iter()
            .find(|e| e.kind == EntityKind::Function && e.name == name)?;
        f.src[v].get(entity.span.clone())
    };
    match (text(BASE), text(x)) {
        (Some(old), Some(new)) => old != new && return_sizes(old) != return_sizes(new),
        _ => false,
    }
}

/// The different numbers of values that the `return`s in `text` seem to have,
/// sorted. Read without a parse, so only a hint.
fn return_sizes(text: &str) -> Vec<usize> {
    let mut sizes = Vec::new();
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
                    let (size, after) = value_size(value);
                    sizes.push(size);
                    rest = after;
                    continue;
                }
            }
        }
        in_word = is_word;
        rest = rest.get(c.len_utf8()..).unwrap_or_default();
    }
    sizes.sort_unstable();
    sizes.dedup();
    sizes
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

/// How many values the function `name` returned in base and on side `y`, and
/// how many it returns on side `x` and in the merge. `None` unless both are
/// certain and differ.
fn size_change(f: &FileAnalysis, x: usize, y: usize, name: &str) -> Option<(usize, usize)> {
    let new = tuple_size(f, x, name)?;
    let old = tuple_size(f, BASE, name)?;
    let kept = new != old
        && (f.src[y] == f.src[BASE] || tuple_size(f, y, name) == Some(old))
        && (f.src[MERGED] == f.src[x] || tuple_size(f, MERGED, name) == Some(new));
    kept.then_some((old, new))
}

/// The length of the tuple that every `return` of the function `name` has in
/// version `v`. `None` if they differ, one is not a plain tuple, or calling
/// the function gives something else.
fn tuple_size(f: &FileAnalysis, v: usize, name: &str) -> Option<usize> {
    let tree = f.tree(v)?;
    let def = top_level_def(tree.root_node(), f.src[v], name)?;
    let mut c = def.walk();
    if def.children(&mut c).any(|n| n.kind() == "async") {
        return None;
    }
    let mut size = None;
    let mut c = def.child_by_field_name("body")?.walk();
    loop {
        let node = c.node();
        let inner = match node.kind() {
            "yield" => return None,
            "function_definition" | "class_definition" | "lambda" => false,
            "return_statement" => {
                let found = plain_tuple_size(node)?;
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

fn finding(
    path: Option<&str>,
    name: &str,
    side: MergeSide,
    (old, new): (usize, usize),
    (count, quote): Added,
) -> Finding {
    let values = |n: usize| if n == 1 { "value" } else { "values" };
    let added = match quote {
        Some(text) => format!("`{text}`"),
        None if count == 1 => format!("an unpacking into {old} {}", values(old)),
        None => format!("{count} unpackings into {old} {}", values(old)),
    };
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::ArityMismatch,
        symbol: name.to_string(),
        side: Some(side),
        message: format!(
            "{} made `{name}` return {new} {}, but {} added {added}",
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

/// Function `name`, which `files[home]` defines and which returned `size`
/// values before the merge.
struct Target<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    home: usize,
    name: &'f str,
    size: usize,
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
        let merged = self.stale(i, MERGED).filter(|found| !found.is_empty())?;
        let old = self.stale(i, x)?;
        let count = merged.len().checked_sub(old.len()).filter(|&n| n > 0)?;
        if self.stale(i, y)?.len() <= self.stale(i, BASE)?.len() {
            return None;
        }
        let mut new = merged;
        for text in old {
            if let Some(at) = new.iter().position(|&n| n == text) {
                new.swap_remove(at);
            }
        }
        // More are left if side `y` also reworded an old one.
        let quote = match new.as_slice() {
            [one] if is_quotable(one) => Some(*one),
            _ => None,
        };
        Some((count, quote))
    }

    /// Whether the merged files together have more stale unpackings than version
    /// `x`: one that only moved to another file was already stale there.
    /// `None` if version `x` of a file can't be read with certainty.
    fn adds_overall(&self, x: usize) -> Option<bool> {
        let (mut before, mut after) = (0, 0);
        for (i, f) in self.files.iter().enumerate() {
            if f.src[MERGED] == f.src[x] {
                continue; // The same count in both.
            }
            before += self.stale(i, x)?.len();
            // Unpackings that may be stale don't count as new ones.
            after += self.stale(i, MERGED).map_or(0, |found| found.len());
        }
        Some(after > before)
    }

    /// The unpackings of a call into `self.size` values in version `v` of file
    /// `i`; `None` if the name may mean something else there.
    fn stale(&self, i: usize, v: usize) -> Option<Vec<&'a str>> {
        let f = self.files.get(i)?;
        let src = f.src[v];
        if f.lang != Language::Python || !mentions(src, self.name) {
            return Some(Vec::new());
        }
        if !f.tree_ok(v) || REPLACES.iter().any(|word| mentions(src, word)) {
            return None;
        }
        let tree = f.tree(v)?;
        let mut unsure = false;
        let mut defs = 0;
        let mut imports = Vec::new();
        let mut calls = Vec::new();
        walk(&tree, |node| {
            if node.kind() == "wildcard_import" {
                unsure = true;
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
            match parent.kind() {
                "call" => calls.push(parent),
                "argument_list" | "keyword_argument" | "decorator" | "return_statement" => {}
                // `m.load = ..` may replace the function.
                "attribute" => unsure = is_field(parent, "attribute", node) && is_target(parent),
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
            (1, []) => return Some(Vec::new()), // Its own function of that name.
            (0, [(module, statement)]) if i != self.home => {
                if !self.reaches(f, v, *module)? {
                    return Some(Vec::new());
                }
                // Elsewhere the name is a builtin, or not defined.
                let scope = binding_scope(*statement)?.byte_range();
                calls.retain(|call| scope.contains(&call.start_byte()));
            }
            _ => return None,
        }
        let stale = calls
            .into_iter()
            .filter_map(|call| unpacking(call, self.size))
            .filter(|&statement| !guarded(statement, src));
        stale.map(|n| src.get(n.byte_range())).collect()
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

/// Whether a `function_definition` is a statement of the module itself.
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
        // Nobody added a use.
        let changed = ("a.py", [TWO, THREE, TWO, THREE]);
        let old = ("b.py", [USE, USE, USE, USE]);
        assert_eq!(run_without_trees([changed, old]), (0, 0));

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
