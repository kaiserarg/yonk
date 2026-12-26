//! A new `s.btn`, `s["btn"]` or `const { btn } = s` in TypeScript or JavaScript
//! after the other side renamed or removed `.btn` in the CSS module (beads
//! yonk-1lp83.229 and yonk-1lp83.387). `s` is the default or namespace import
//! of a relative `*.module.css` file. That import is an object with only the
//! names the file itself has, so a class that is gone reads as `undefined`,
//! without an error: git merges this clean.
//!
//! Reported is a key that the using side reads more often than base did, that
//! the merge still reads, and whose class base and the using side have. The
//! forms count together: `s.btn` rewritten as `s["btn"]` is no new use. The
//! removing side must not use it any more: it was broken before the merge.
//!
//! Every doubt means no finding:
//!
//! - The CSS ([`classes`]) must be plain in all four versions: no
//!   `composes: .. from`, `@import`, `@value`, `:global`, `:local`, escapes,
//!   variables or built names (`&-x`), and no at-rule that is not known.
//!   `.module.scss` and `.module.less` files are never read.
//! - The name must be nowhere in the CSS of the removing side or the merge,
//!   whatever its case, `-` and `_`: a loader may export `.btn-primary` as
//!   `btnPrimary`, and `@keyframes btn` and `#btn` are exported too.
//! - In a file that imports the CSS ([`uses`]), every use of the name `s` must
//!   be the import, a type, the read of a member, or the value of a `const`
//!   pattern without a type whose keys are all plain names.
//! - A use that copes with `undefined` (`s.btn ?? ""`, `s?.btn`,
//!   `if (s.btn)`, `const { btn = "" } = s`) hides the others of that key in
//!   its file. After `const { btn } = s`, so does any `btn ?? ""` in the file,
//!   whatever its scope.
//! - Tests are skipped, as CSS is often mocked there.
//!
//! Still missed: a computed or template key (`` s[`btn`] ``) and one with a
//! `-` (`s["btn-x"]`); every use in a file that destructures `s` in another
//! way: a renamed key (`{ btn: b }`), a rest element, `let` or `var`, a type
//! annotation, or an assignment (`({ btn } = s)`); named imports, path aliases
//! and `require`; `.vue` and `.svelte` importers; files that pass `s` on, as in
//! `classNames.bind(s)`; a deleted CSS file; a rename that only changes case,
//! `-` or `_`; and a name that is still anywhere in the CSS, even in a comment
//! or a value.
//!
//! The CSS is compared as text first, so a merge in which no side removed a
//! class that a changed importer names costs no parse and no tree walk.

use super::{
    is_prose_path, mentions, node_field, plain_string, uses_ts, walk, FileAnalysis, FileVersions,
    Finding, FindingKind, MergeSide, RepoFiles, BASE, MAX_FILE_BYTES, MERGED,
};
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// The at-rules that neither make names nor bring any in from elsewhere.
const AT_RULES: [&str; 15] = [
    "media",
    "supports",
    "keyframes",
    "-webkit-keyframes",
    "layer",
    "container",
    "font-face",
    "charset",
    "page",
    "property",
    "starting-style",
    "scope",
    "namespace",
    "counter-style",
    "apply",
];

/// What a CSS module may hold, outside comments and strings, that makes its
/// names unclear.
const UNCLEAR: [&str; 7] = ["$", "#{", "@{", ":global", ":local", ":export", ":import"];

/// Names every object has, or that the import has for itself.
const BUILT_IN: [&str; 5] = [
    "default",
    "constructor",
    "toString",
    "valueOf",
    "hasOwnProperty",
];

pub(super) fn run(
    files: &[FileVersions],
    analyses: &[FileAnalysis],
    _repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    for css in files {
        if !css.path.ends_with(".module.css") || css.base == css.merged {
            continue;
        }
        // In the order of `BASE`, `OURS`, `THEIRS` and `MERGED`.
        let texts = [css.base, css.ours, css.theirs, css.merged];
        if texts
            .iter()
            .any(|t| t.is_empty() || t.len() > MAX_FILE_BYTES)
        {
            continue;
        }
        let Some(classes) = texts.iter().map(|t| classes(t)).collect::<Option<Vec<_>>>() else {
            continue;
        };
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let lost = lost(&texts, &classes, side);
            if !lost.is_empty() {
                report(files, analyses, css.path, &lost, side, out);
            }
        }
    }
}

/// The classes `side` removed that a member access can name, in order.
fn lost<'c>(texts: &[&str; 4], classes: &'c [HashSet<String>], side: MergeSide) -> Vec<&'c str> {
    let (x, y) = (side.version(), side.other().version());
    let mut lost: Vec<&str> = classes[BASE]
        .iter()
        .filter(|c| classes[y].contains(*c) && !classes[x].contains(*c))
        .map(String::as_str)
        .filter(|c| !c.contains('-') && !BUILT_IN.contains(c))
        .collect();
    for v in [x, MERGED] {
        if lost.is_empty() {
            break;
        }
        let names: HashSet<String> = texts[v].split(|c| !is_name(c)).map(folded).collect();
        lost.retain(|c| !names.contains(&folded(c)));
    }
    lost.sort_unstable();
    lost
}

/// Whether `c` can be in a CSS name.
fn is_name(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-') || !c.is_ascii()
}

/// `name` in the one spelling that all its camel-cased forms share.
fn folded(name: &str) -> String {
    name.chars()
        .filter(|c| !matches!(c, '-' | '_'))
        .flat_map(char::to_lowercase)
        .collect()
}

/// The classes in the selectors of `css`. `None` if it may export other names.
fn classes(css: &str) -> Option<HashSet<String>> {
    let css = uncommented(css)?;
    if UNCLEAR.iter().any(|u| css.contains(u)) {
        return None;
    }
    // `&-x` and `&x` build a name in nested CSS.
    let mut after = css.split('&').skip(1);
    if after.any(|text| text.starts_with(is_name)) {
        return None;
    }
    let mut out = HashSet::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (i, c) in css.char_indices() {
        if !matches!(c, '{' | '}' | ';') {
            continue;
        }
        let piece = css.get(start..i)?.trim();
        start = i + c.len_utf8();
        if !is_plain(piece) {
            return None;
        }
        match c {
            '{' => {
                depth += 1;
                if !piece.starts_with('@') {
                    out.extend(selected(piece));
                }
            }
            '}' => depth = depth.checked_sub(1)?,
            _ => {}
        }
    }
    (depth == 0 && is_plain(css.get(start..)?.trim())).then_some(out)
}

/// Whether a declaration, selector or at-rule takes no names from elsewhere.
fn is_plain(piece: &str) -> bool {
    if let Some(rule) = piece.strip_prefix('@') {
        let name = rule.split(|c| !is_name(c)).next().unwrap_or_default();
        return AT_RULES.iter().any(|r| r.eq_ignore_ascii_case(name));
    }
    let composes = piece
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case("compose"));
    !composes
        || !piece
            .split(|c| !is_name(c))
            .any(|word| word.eq_ignore_ascii_case("from"))
}

/// Each `x` of a `.x` in `selector`.
fn selected(selector: &str) -> impl Iterator<Item = String> + '_ {
    selector.split('.').skip(1).filter_map(|text| {
        let name = text.split(|c| !is_name(c)).next()?;
        let first = name.chars().next()?;
        (!first.is_ascii_digit()).then(|| name.to_string())
    })
}

/// `css` with a space for each comment and string. `None` if one does not end
/// or there is an escape outside them.
fn uncommented(css: &str) -> Option<String> {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(at) = rest.find(['/', '"', '\'', '\\']) {
        out.push_str(rest.get(..at)?);
        rest = rest.get(at..)?;
        if let Some(comment) = rest.strip_prefix("/*") {
            rest = comment.split_once("*/")?.1;
            out.push(' ');
        } else if let Some(text) = rest.strip_prefix('/') {
            rest = text;
            out.push('/');
        } else {
            rest = after_string(rest)?;
            out.push(' ');
        }
    }
    out.push_str(rest);
    Some(out)
}

/// What follows the string that `text` starts with, `None` if there is none.
fn after_string(text: &str) -> Option<&str> {
    let mut chars = text.chars();
    let quote = chars.next().filter(|c| matches!(c, '"' | '\''))?;
    loop {
        match chars.next()? {
            '\\' => {
                chars.next()?;
            }
            '\n' | '\r' => return None,
            c if c == quote => return Some(chars.as_str()),
            _ => {}
        }
    }
}

/// Report each use that the other side added of a class in `lost`, which
/// `side` removed from the CSS module at `css`.
fn report(
    files: &[FileVersions],
    analyses: &[FileAnalysis],
    css: &str,
    lost: &[&str],
    side: MergeSide,
    out: &mut Vec<Finding>,
) {
    let mut added: Vec<(&str, &str, String)> = Vec::new();
    for f in analyses {
        if let Some(path) = f.path {
            let keys = added_keys(f, path, css, lost, side.other().version());
            let keys = keys.unwrap_or_default().into_iter();
            added.extend(keys.map(|(key, text)| (path, key, text)));
        }
    }
    if added.is_empty() {
        return;
    }
    let keys: HashSet<&str> = added.iter().map(|(_, key, _)| *key).collect();
    let kept = still_used(files, analyses, css, &keys, side.version());
    let (by, other, name) = (side.name(), side.other().name(), file_name(css));
    for (path, key, text) in added {
        if kept.contains(key) {
            continue;
        }
        out.push(Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: key.to_string(),
            side: Some(side),
            message: format!(
                "{by} renamed or removed the class `.{key}` in `{name}`, but {other} added a use \
                 of it (`{text}`) that the merge kept, which is now `undefined`"
            ),
        });
    }
}

/// The keys in `lost` that version `y` of `f` uses more often than base and
/// the merge still uses, each with the text of such a use. `None` if unknown.
fn added_keys<'k>(
    f: &FileAnalysis,
    path: &str,
    css: &str,
    lost: &[&'k str],
    y: usize,
) -> Option<Vec<(&'k str, String)>> {
    if !uses_ts(f.lang) || f.src[y] == f.src[BASE] || is_skipped(path) {
        return None;
    }
    let named = |v: usize, key: &str| mentions(f.src[v], key);
    if [y, MERGED]
        .iter()
        .any(|&v| !f.src[v].contains(file_name(css)))
        || !lost.iter().any(|k| named(y, k) && named(MERGED, k))
    {
        return None;
    }
    let merged = uses(f, MERGED, css)?;
    let mut added: Vec<(&str, &Reads)> = lost
        .iter()
        .filter(|k| !merged.unclear.contains(*k))
        .filter_map(|k| Some((*k, merged.reads.get(k)?)))
        .collect();
    if added.is_empty() {
        return None;
    }
    let count = |uses: &Uses, key: &str| uses.reads.get(key).map_or(0, Reads::total);
    let before = uses(f, BASE, css)?;
    if f.src[y] == f.src[MERGED] {
        added.retain(|(k, _)| count(&merged, k) > count(&before, k));
    } else {
        let using = uses(f, y, css)?;
        added.retain(|(k, _)| count(&using, k) > count(&before, k));
    }
    let text = |(key, reads): (&'k str, &Reads)| (key, reads.text(key, before.reads.get(key)));
    Some(added.into_iter().map(text).collect())
}

/// Which of `keys` version `x` of any file uses, or may use.
fn still_used<'k>(
    files: &[FileVersions],
    analyses: &[FileAnalysis],
    css: &str,
    keys: &HashSet<&'k str>,
    x: usize,
) -> HashSet<&'k str> {
    let analyzed: HashMap<&str, &FileAnalysis> = analyses
        .iter()
        .filter(|a| uses_ts(a.lang))
        .filter_map(|a| Some((a.path?, a)))
        .collect();
    let mut kept = HashSet::new();
    for f in files {
        let src = [f.base, f.ours, f.theirs, f.merged][x];
        if f.path == css || is_prose_path(f.path) || !src.contains(file_name(css)) {
            continue;
        }
        let named: Vec<&str> = keys.iter().copied().filter(|k| mentions(src, k)).collect();
        if named.is_empty() {
            continue;
        }
        // A file that can't be read, such as a `.vue` one, may use them all.
        let found = analyzed.get(f.path).and_then(|a| uses(a, x, css));
        kept.extend(named.into_iter().filter(|k| {
            found
                .as_ref()
                .map_or(true, |u| u.reads.contains_key(k) || u.unclear.contains(k))
        }));
    }
    kept
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Whether the file at `path` has only types, or is a test, which may mock CSS.
fn is_skipped(path: &str) -> bool {
    let name = file_name(path);
    name.contains(".d.")
        || name.contains(".test.")
        || name.contains(".spec.")
        || path
            .split('/')
            .any(|part| matches!(part, "__tests__" | "__mocks__"))
}

/// How a use is written.
#[derive(Clone, Copy)]
enum Form {
    /// `s.btn`
    Dot,
    /// `s["btn"]`
    Bracket,
    /// `const { btn } = s`
    Pattern,
}

/// The reads of one key in one version of a file.
struct Reads<'a> {
    /// The name of the import.
    local: &'a str,
    /// How often in each [`Form`].
    counts: [usize; 3],
}

impl Reads<'_> {
    fn total(&self) -> usize {
        self.counts.iter().sum()
    }

    /// A read of `key` as written here, in a form more frequent than `before`
    /// if there is one.
    fn text(&self, key: &str, before: Option<&Reads>) -> String {
        let forms = [Form::Dot, Form::Bracket, Form::Pattern];
        let now = |form: &Form| self.counts[*form as usize];
        let old = |form: &Form| before.map_or(0, |b| b.counts[*form as usize]);
        let form = forms
            .iter()
            .find(|f| now(f) > old(f))
            .or_else(|| forms.iter().find(|f| now(f) > 0));
        let local = self.local;
        match form {
            Some(Form::Bracket) => format!("{local}[\"{key}\"]"),
            Some(Form::Pattern) => format!("const {{ {key} }} = {local}"),
            Some(Form::Dot) | None => format!("{local}.{key}"),
        }
    }
}

/// How one version of a file uses a CSS module.
#[derive(Default)]
struct Uses<'a> {
    /// The keys it reads, in any [`Form`].
    reads: HashMap<&'a str, Reads<'a>>,
    /// The keys it reads where `undefined` does no harm.
    unclear: HashSet<&'a str>,
}

impl<'a> Uses<'a> {
    fn read(&mut self, key: &'a str, local: &'a str, form: Form) {
        let counts = [0; 3];
        let reads = self.reads.entry(key).or_insert(Reads { local, counts });
        reads.counts[form as usize] += 1;
    }
}

/// The uses of the CSS module at `css` in version `v` of `f`. `None` if the
/// import is used in a way that is not understood.
fn uses<'a>(f: &FileAnalysis<'a>, v: usize, css: &str) -> Option<Uses<'a>> {
    let src = f.src[v];
    let mut out = Uses::default();
    if !src.contains(file_name(css)) {
        return Some(out);
    }
    if !f.tree_ok(v) {
        return None;
    }
    let tree = f.tree(v)?;
    let bindings = bindings(tree.root_node(), src, f.path?, css);
    if bindings.is_empty() {
        return Some(out);
    }
    let mut understood = true;
    // The names that a pattern such as `const { btn } = s` declares.
    let mut destructured: HashSet<&str> = HashSet::new();
    walk(&tree, |node| {
        let is_class = || node.parent().is_some_and(|p| p.kind().contains("class"));
        let is_named = match node.kind() {
            "identifier"
            | "shorthand_property_identifier"
            | "shorthand_property_identifier_pattern" => true,
            // `class s {}` in TypeScript.
            "type_identifier" => is_class(),
            _ => false,
        };
        if !understood || !is_named {
            return;
        }
        let Some(&(_, local)) = bindings
            .iter()
            .find(|(_, local)| src.get(node.byte_range()) == Some(*local))
        else {
            return;
        };
        if bindings.iter().any(|(id, _)| *id == node.id()) || is_in_type_query(node) {
            return;
        }
        let (object, Some(p)) = outermost(node, false) else {
            understood = false;
            return;
        };
        match p.kind() {
            "member_expression" | "subscript_expression"
                if is_field(p, "object", object) && !is_written(p, src) =>
            {
                let Some((key, form)) = member(p, src) else {
                    return;
                };
                if is_optional(p) || copes(p, src) {
                    out.unclear.insert(key);
                } else {
                    out.read(key, local, form);
                }
            }
            "variable_declarator" if is_field(p, "value", object) => {
                let Some(keys) = pattern_keys(p, src) else {
                    understood = false;
                    return;
                };
                for (key, has_default) in keys {
                    if has_default {
                        out.unclear.insert(key);
                    } else {
                        out.read(key, local, Form::Pattern);
                        destructured.insert(key);
                    }
                }
            }
            _ => understood = false,
        }
    });
    if !understood {
        return None;
    }
    if !destructured.is_empty() {
        walk(&tree, |node| {
            if node.kind() != "identifier" {
                return;
            }
            let name = src.get(node.byte_range());
            if let Some(name) = name.filter(|n| destructured.contains(n) && copes(node, src)) {
                out.unclear.insert(name);
            }
        });
    }
    Some(out)
}

/// The keys that a declaration such as `const { btn, z = "" } = s` reads, and
/// whether each has a default value. `None` unless it is a `const` without a
/// type and all its keys are plain names.
fn pattern_keys<'a>(declarator: Node, src: &'a str) -> Option<Vec<(&'a str, bool)>> {
    let declaration = declarator.parent()?;
    let pattern = declarator.child_by_field_name("name")?;
    if declaration.kind() != "lexical_declaration"
        || node_field(declaration, "kind", src) != Some("const")
        || declarator.child_by_field_name("type").is_some()
        || pattern.kind() != "object_pattern"
    {
        return None;
    }
    let mut keys = Vec::new();
    let mut c = pattern.walk();
    for part in pattern.named_children(&mut c) {
        let (name, has_default) = match part.kind() {
            "comment" => continue,
            "object_assignment_pattern" => (part.child_by_field_name("left")?, true),
            _ => (part, false),
        };
        if name.kind() != "shorthand_property_identifier_pattern" {
            return None;
        }
        keys.push((src.get(name.byte_range())?, has_default));
    }
    Some(keys)
}

/// The default and namespace imports of the CSS module at `css`: the id of
/// each name's node, and the name.
fn bindings<'a>(root: Node, src: &'a str, importer: &str, css: &str) -> Vec<(usize, &'a str)> {
    let mut out = Vec::new();
    let mut c = root.walk();
    for import in root.named_children(&mut c) {
        if import.kind() != "import_statement" {
            continue;
        }
        let leads = import
            .child_by_field_name("source")
            .and_then(|s| plain_string(s, src))
            .filter(|s| s.starts_with("./") || s.starts_with("../"))
            .and_then(|s| target(importer, s))
            .is_some_and(|t| t == css);
        if !leads {
            continue;
        }
        let mut c = import.walk();
        for clause in import.named_children(&mut c) {
            if clause.kind() != "import_clause" {
                continue;
            }
            let mut c = clause.walk();
            for part in clause.named_children(&mut c) {
                let mut c = part.walk();
                let name = match part.kind() {
                    "identifier" => Some(part),
                    "namespace_import" => part
                        .named_children(&mut c)
                        .find(|n| n.kind() == "identifier"),
                    _ => None,
                };
                out.extend(name.and_then(|n| Some((n.id(), src.get(n.byte_range())?))));
            }
        }
    }
    out
}

/// The path that the relative `source` in the file at `importer` spells out.
/// `None` above the repository root.
fn target(importer: &str, source: &str) -> Option<String> {
    let mut parts: Vec<&str> = importer.split('/').collect();
    parts.pop();
    for part in source.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// The key that a member access names, and how. `None` for a computed key.
fn member<'a>(access: Node, src: &'a str) -> Option<(&'a str, Form)> {
    if access.kind() == "subscript_expression" {
        let index = access.child_by_field_name("index")?;
        return Some((plain_string(index, src)?, Form::Bracket));
    }
    let property = access
        .child_by_field_name("property")
        .filter(|p| p.kind() == "property_identifier")?;
    Some((src.get(property.byte_range())?, Form::Dot))
}

/// Whether `node` is in the `s.btn` of a type `typeof s.btn`.
fn is_in_type_query(mut node: Node) -> bool {
    while let Some(parent) = node.parent() {
        match parent.kind() {
            "type_query" => return true,
            "member_expression" | "subscript_expression" => node = parent,
            _ => return false,
        }
    }
    false
}

/// `node` with the parentheses and `!` around it (with `casts`, also `as T`,
/// `satisfies T` and `<T>`), and the parent of that.
fn outermost(mut node: Node, casts: bool) -> (Node, Option<Node>) {
    loop {
        let parent = node.parent();
        match parent.map(|p| (p, p.kind())) {
            Some((p, "parenthesized_expression" | "non_null_expression")) => node = p,
            Some((p, "as_expression" | "satisfies_expression" | "type_assertion")) if casts => {
                node = p;
            }
            _ => return (node, parent),
        }
    }
}

fn is_field(parent: Node, field: &str, node: Node) -> bool {
    parent
        .child_by_field_name(field)
        .is_some_and(|n| n.id() == node.id())
}

/// Whether the member access `node` is assigned to or deleted.
fn is_written(node: Node, src: &str) -> bool {
    let (node, Some(parent)) = outermost(node, true) else {
        return false;
    };
    match parent.kind() {
        "assignment_expression"
        | "augmented_assignment_expression"
        | "for_in_statement"
        | "assignment_pattern"
        | "object_assignment_pattern" => is_field(parent, "left", node),
        "pair_pattern" => is_field(parent, "value", node),
        "array_pattern" | "object_pattern" | "rest_pattern" | "update_expression" => true,
        "unary_expression" => node_field(parent, "operator", src) == Some("delete"),
        _ => false,
    }
}

/// Whether a member access or call has `?.`. The TypeScript grammar gives a
/// call's no field.
fn is_optional(node: Node) -> bool {
    let mut c = node.walk();
    let found = node
        .children(&mut c)
        .any(|n| matches!(n.kind(), "optional_chain" | "?."));
    found
}

/// Whether the code around the member access `node` copes with `undefined`.
fn copes(node: Node, src: &str) -> bool {
    let (node, Some(parent)) = outermost(node, true) else {
        return false;
    };
    match parent.kind() {
        "binary_expression" => match node_field(parent, "operator", src) {
            Some("??" | "||" | "&&") => is_field(parent, "left", node),
            Some("==" | "!=" | "===" | "!==") => true,
            _ => false,
        },
        "unary_expression" => matches!(node_field(parent, "operator", src), Some("typeof" | "!")),
        "if_statement" | "ternary_expression" | "while_statement" | "do_statement" => {
            is_field(parent, "condition", node)
        }
        "member_expression" | "subscript_expression" => {
            is_field(parent, "object", node) && is_optional(parent)
        }
        "call_expression" => is_field(parent, "function", node) && is_optional(parent),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, FileVersions};
    use super::{classes, run};

    const CSS: &str = ".btn { color: red }\n.z { color: blue }\n";
    const BASE: &str = "import s from \"./a.module.css\"\nexport const z = s.z\n";

    /// The findings of a merge in which theirs turns the CSS module into `css`
    /// and ours turns its importer into `importer`, and how many parses they
    /// took.
    fn check(css: &str, importer: &str) -> (usize, usize) {
        let versions = [
            FileVersions {
                path: "a.module.css",
                base: CSS,
                ours: CSS,
                theirs: css,
                merged: css,
            },
            FileVersions {
                path: "b.tsx",
                base: BASE,
                ours: importer,
                theirs: BASE,
                merged: importer,
            },
        ];
        // Without kept trees, every tree the check asks for is a parse.
        let files: Vec<_> = versions
            .iter()
            .filter_map(|f| analyze_file(f, false))
            .collect();
        assert_eq!(files.len(), 1, "the importer parses");
        let parses = || crate::parse::CACHED_PARSES.with(|n| n.get());
        let before = parses();
        let mut out = Vec::new();
        run(&versions, &files, None, &mut out);
        (out.len(), parses() - before)
    }

    #[test]
    fn it_parses_nothing_unless_an_importer_names_a_lost_class() {
        for line in [
            "export const b = s.btn",
            "export const b = s[\"btn\"]",
            "export const { btn } = s",
        ] {
            it_parses_only_for_a_lost_class(&format!("{BASE}{line}\n"));
        }
    }

    /// `used` is `BASE` with a use of `.btn`.
    fn it_parses_only_for_a_lost_class(used: &str) {
        let renamed = CSS.replace(".btn", ".button");
        for (name, css, importer) in [
            (
                "only a color",
                CSS.replace("red", "green"),
                used.to_string(),
            ),
            ("a class added", format!("{CSS}.y {{}}\n"), used.to_string()),
            ("no new use", renamed.clone(), BASE.to_string()),
            (
                "another key",
                renamed.clone(),
                format!("{BASE}export const y = s.z\n"),
            ),
            (
                "another file",
                renamed.clone(),
                used.replace("a.module", "b.module"),
            ),
        ] {
            assert_eq!(check(&css, &importer), (0, 0), "{name}");
        }
        let (found, parses) = check(&renamed, used);
        assert_eq!(found, 1, "{used}");
        assert!(parses > 0, "the counts above would miss a parse");
    }

    #[test]
    fn classes_are_read_from_selectors_only() {
        let sorted = |css: &str| {
            classes(css).map(|found| {
                let mut found: Vec<String> = found.into_iter().collect();
                found.sort();
                found
            })
        };
        for (css, expected) in [
            ("", &[][..]),
            (
                ".a.b > .c-d:not(.e), #f { margin: .5em }",
                &["a", "b", "c-d", "e"],
            ),
            (
                "@media (min-width: 1.5em) { .a { & .b { top: 0 } } }",
                &["a", "b"],
            ),
            ("@charset \"x\"; .a { background: url(x.png) }", &["a"]),
            ("/* .no { */ .a::after { content: \"} .no {\" }", &["a"]),
            ("@keyframes k { 12.5% { top: 0 } }", &[]),
            (".é { composes: a }", &["é"]),
        ] {
            let expected: Vec<String> = expected.iter().map(|s| s.to_string()).collect();
            assert_eq!(sorted(css), Some(expected), "{css}");
        }
        for css in [
            "{",
            "}",
            "/*",
            "\"",
            "\"\\",
            ".a { content: \"\n\" }",
            ".a\\:b {}",
            ".a { &-b {} }",
            ".a { &é {} }",
            "$x: 1;",
            ".#{x} {}",
            ".@{x} {}",
            ":global .a {}",
            ":export { a: b }",
            "@import \"x\"",
            "@value a: b;",
            "@mixin x { .a {} }",
            ".a { composes: b from \"./b.css\" }",
            ".a { composes: b from global }",
        ] {
            assert_eq!(sorted(css), None, "{css}");
        }
    }
}
