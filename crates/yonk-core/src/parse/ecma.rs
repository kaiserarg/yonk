//! TypeScript, TSX and JavaScript language packs. They share one collector:
//! the three grammars agree on every node kind it looks at.

use super::{
    block_scope, canonical_name, computed_expression, escaped_adds, field_text, in_block, leading_start, named_children, owns_lines,
    push_class, push_class_nested, push_statement, split_member, statement_key, text, Item, LanguagePack,
    BLOCK_SEP, CALLEE_GROUP, MAX_BLOCK_DEPTH, MAX_CLASS_NESTING,
};
use crate::merge::known_member_name;
use crate::{Entity, EntityKind, Language};
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

pub(super) const PACKS: &[&dyn LanguagePack] = &[&TypeScript, &Tsx, &JavaScript];

/// `.ts`, `.mts`, `.cts`: the TypeScript grammar. JSX in a `.ts` file (or
/// TSX source handed over without a path) gets a TSX retry.
struct TypeScript;

impl LanguagePack for TypeScript {
    fn name(&self) -> &'static str {
        "typescript"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["ts", "mts", "cts"]
    }
    fn grammar(&self) -> tree_sitter::Language {
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()
    }
    fn fallback(&self) -> Option<Language> {
        Some(Language::Tsx)
    }
    fn collect(&self, root: Node, src: &str, items: &mut Vec<Item>) {
        collect(root, src, items);
    }
    fn call_key(&self, stmt: Node, src: &str) -> Option<String> {
        call_key(stmt, src)
    }
    fn container_changed(&self, versions: &[&[Entity]]) -> bool {
        kind_changed(versions)
    }
    fn form_changed(&self, versions: &[&[Entity]]) -> bool {
        suite_form_changed(versions)
    }
    fn rival_adds(&self, versions: &[&[Entity]]) -> Option<[Vec<String>; 2]> {
        rival_units(versions)
    }
    fn container_label(&self, kind: EntityKind, text: &str) -> Option<&'static str> {
        container_label(kind, text)
    }
    fn member_label(&self, container: &str, text: &str) -> Option<&'static str> {
        member_label(container, text)
    }
    fn display_name(&self, label: &str, name: &str) -> Option<String> {
        display_name(label, name)
    }
}

/// `.tsx`: the TSX grammar directly, so a `.tsx` file never pays for a
/// failed TypeScript parse first. No retry: TSX rejects `<T>x` assertions.
struct Tsx;

impl LanguagePack for Tsx {
    fn name(&self) -> &'static str {
        "tsx"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["tsx"]
    }
    fn grammar(&self) -> tree_sitter::Language {
        tree_sitter_typescript::LANGUAGE_TSX.into()
    }
    fn collect(&self, root: Node, src: &str, items: &mut Vec<Item>) {
        collect(root, src, items);
    }
    fn call_key(&self, stmt: Node, src: &str) -> Option<String> {
        call_key(stmt, src)
    }
    fn container_changed(&self, versions: &[&[Entity]]) -> bool {
        kind_changed(versions)
    }
    fn form_changed(&self, versions: &[&[Entity]]) -> bool {
        suite_form_changed(versions)
    }
    fn rival_adds(&self, versions: &[&[Entity]]) -> Option<[Vec<String>; 2]> {
        rival_units(versions)
    }
    fn container_label(&self, kind: EntityKind, text: &str) -> Option<&'static str> {
        container_label(kind, text)
    }
    fn member_label(&self, container: &str, text: &str) -> Option<&'static str> {
        member_label(container, text)
    }
    fn display_name(&self, label: &str, name: &str) -> Option<String> {
        display_name(label, name)
    }
}

/// `.js`, `.jsx`, `.mjs`, `.cjs`: the JavaScript grammar (which parses JSX).
struct JavaScript;

impl LanguagePack for JavaScript {
    fn name(&self) -> &'static str {
        "javascript"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["js", "jsx", "mjs", "cjs"]
    }
    fn grammar(&self) -> tree_sitter::Language {
        tree_sitter_javascript::LANGUAGE.into()
    }
    fn collect(&self, root: Node, src: &str, items: &mut Vec<Item>) {
        collect(root, src, items);
    }
    fn call_key(&self, stmt: Node, src: &str) -> Option<String> {
        call_key(stmt, src)
    }
    fn container_changed(&self, versions: &[&[Entity]]) -> bool {
        kind_changed(versions)
    }
    fn form_changed(&self, versions: &[&[Entity]]) -> bool {
        suite_form_changed(versions)
    }
    fn rival_adds(&self, versions: &[&[Entity]]) -> Option<[Vec<String>; 2]> {
        rival_units(versions)
    }
    fn container_label(&self, kind: EntityKind, text: &str) -> Option<&'static str> {
        container_label(kind, text)
    }
    fn member_label(&self, container: &str, text: &str) -> Option<&'static str> {
        member_label(container, text)
    }
    fn display_name(&self, label: &str, name: &str) -> Option<String> {
        display_name(label, name)
    }
}

/// Collect the top-level entities of a `program` node.
fn collect(root: Node, src: &str, items: &mut Vec<Item>) {
    let children = named_children(root);
    // Item ranges of the test suites split into members (`push_suite`).
    let mut suites = Vec::new();
    for (i, node) in children.iter().enumerate() {
        let before = items.len();
        collect_one(&children, i, *node, src, items);
        if node.kind() == "expression_statement"
            && items.get(before).is_some_and(|h| h.kind == EntityKind::Class)
        {
            suites.push(before..items.len());
        }
    }
    if !suites.is_empty() {
        unsplit_repeated_suites(items, &suites);
    }
}

/// One top-level node of [`collect`], `children[i]`.
fn collect_one(children: &[Node], i: usize, node: Node, src: &str, items: &mut Vec<Item>) {
    match node.kind() {
        // A bare `{ ... }` block.
        "statement_block" => block(node, BARE_BLOCK, src, items, 1),
        // `declare global { ... }`: its block is its first named child.
        "ambient_declaration"
            if node
                .named_child(0)
                .is_some_and(|c| c.kind() == "statement_block") =>
        {
            if let Some(body) = node.named_child(0) {
                block(body, DECLARE_GLOBAL, src, items, 1);
            }
        }
        // `(function () { ... })()` and friends: a wrapped module.
        "expression_statement" if iife(node, src).is_some() => {
            if let Some((body, label)) = iife(node, src) {
                block(body, &block_scope("", &label), src, items, 1);
            }
        }
        _ => {
            let start = leading_start(children, i, src);
            declaration(node, node, start, src, items);
        }
    }
}

/// The body and block label of an immediately invoked function expression
/// statement, the wrapper of a bundled or browser module:
///
/// - `(function () { ... })();` and `(function () { ... }());`
/// - `(function () { ... }).call(this);` (or `.apply(...)`)
/// - `!function () { ... }();` (or `+`, `-`, `~`, `void`)
///
/// and the same with an arrow function (`(() => { ... })();`), async or not.
/// The body's definitions are entities named after the wrapper's opening
/// line, `{` left out: `(function ()/f`, `!function($)/g`. Only a wrapper
/// that owns its lines splits: the statement starts its line, its opening
/// line ends with the body's `{`, and the body's `}` starts the line that
/// ends the statement. The wrapper's own lines (the opener, the closer
/// with its call) then stay interstitial, byte for byte, and an edit both
/// sides make to them conflicts as one to any block's opener does. `None`
/// for anything else (arguments after the body over several lines, as in a
/// UMD wrapper), which stays one interstitial as before.
fn iife<'t>(stmt: Node<'t>, src: &str) -> Option<(Node<'t>, String)> {
    if stmt.kind() != "expression_statement" {
        return None;
    }
    // `(x)` unwrapped, comments aside.
    let unparen = |mut n: Node<'t>| {
        for _ in 0..MAX_BLOCK_DEPTH {
            if n.kind() != "parenthesized_expression" {
                break;
            }
            n = n.named_children(&mut n.walk()).find(|c| c.kind() != "comment")?;
        }
        Some(n)
    };
    let mut expr = stmt.named_child(0)?;
    if expr.kind() == "unary_expression" {
        let op = text(expr.child_by_field_name("operator")?, src);
        if !matches!(op, "!" | "+" | "-" | "~" | "void") {
            return None;
        }
        expr = expr.child_by_field_name("argument")?;
    }
    let call = unparen(expr)?;
    if call.kind() != "call_expression" {
        return None;
    }
    let mut callee = call.child_by_field_name("function")?;
    if callee.kind() == "member_expression" {
        if !matches!(field_text(callee, "property", src)?, "call" | "apply") {
            return None;
        }
        callee = callee.child_by_field_name("object")?;
    }
    let func = unparen(callee)?;
    if !matches!(
        func.kind(),
        "function_expression" | "function" | "arrow_function"
    ) {
        return None;
    }
    let body = func
        .child_by_field_name("body")
        .filter(|b| b.kind() == "statement_block")?;
    let (start, open, close, end) = (
        stmt.start_byte(),
        body.start_byte(),
        body.end_byte(),
        stmt.end_byte(),
    );
    let bytes = src.as_bytes();
    let opener = src.get(start..open)?;
    let label = opener.trim();
    let owned = !label.is_empty()
        && !opener.contains('\n')
        && !label.contains([BLOCK_SEP, '#'])
        && owns_lines(src, start, open + 1)
        && close > open + 1
        && bytes.get(close - 1) == Some(&b'}')
        && !src.get(close..end)?.contains('\n')
        && owns_lines(src, close - 1, end);
    owned.then(|| (body, label.to_string()))
}

/// The block label of a bare top-level `{ ... }` block.
const BARE_BLOCK: &str = "{}";

/// The block label of `declare global { ... }`.
const DECLARE_GLOBAL: &str = "declare global";

/// Classify `decl`, recording an item spanning `start..outer.end_byte()`.
/// `outer` is the statement that wraps `decl` (`export`, `declare`), or
/// `decl` itself.
fn declaration(decl: Node, outer: Node, start: usize, src: &str, items: &mut Vec<Item>) {
    let end = outer.end_byte();
    let mut push = |kind, name: &str| {
        items.push(Item {
            kind,
            name: name.to_string(),
            start,
            end,
        })
    };
    match decl.kind() {
        "import_statement" => push(EntityKind::Import, "import"),
        "function_declaration"
        | "generator_function_declaration"
        | "function_signature"
        | "function_expression"
        | "generator_function" => {
            push(
                EntityKind::Function,
                field_text(decl, "name", src).unwrap_or("default"),
            );
        }
        "class_declaration" | "abstract_class_declaration" | "class" => {
            let name = field_text(decl, "name", src).unwrap_or("default");
            let members = decl
                .child_by_field_name("body")
                .map(named_children)
                .unwrap_or_default();
            push_class(items, name, start, end, &members, src, member_name);
        }
        "interface_declaration" | "type_alias_declaration" | "enum_declaration" => {
            if let Some(name) = field_text(decl, "name", src) {
                if !push_type_members(decl, name, start, end, src, items) {
                    items.push(Item {
                        kind: EntityKind::Type,
                        name: name.to_string(),
                        start,
                        end,
                    });
                }
            }
        }
        "module" | "internal_module" => {
            if let Some(name) = field_text(decl, "name", src) {
                push(EntityKind::Type, name);
            }
        }
        "lexical_declaration" | "variable_declaration" => {
            let declarators = named_children(decl);
            let Some(first) = declarators
                .iter()
                .find(|d| d.kind() == "variable_declarator")
            else {
                return;
            };
            let Some(name) = field_text(*first, "name", src) else {
                return;
            };
            let is_fn = declarators.len() == 1
                && first.child_by_field_name("value").is_some_and(|v| {
                    matches!(
                        v.kind(),
                        "arrow_function"
                            | "function_expression"
                            | "function"
                            | "generator_function"
                    )
                });
            let kind = if is_fn {
                EntityKind::Function
            } else {
                EntityKind::Constant
            };
            push(kind, name);
        }
        "export_statement" => {
            if let Some(inner) = decl.child_by_field_name("declaration") {
                declaration(inner, outer, start, src, items);
            } else if let Some(value) = decl.child_by_field_name("value") {
                // `export default <expr>`: named functions/classes keep their
                // name, anything else is the module's `default` constant.
                let before = items.len();
                declaration(value, outer, start, src, items);
                if items.len() == before {
                    items.push(Item {
                        kind: EntityKind::Constant,
                        name: "default".to_string(),
                        start,
                        end,
                    });
                }
            }
        }
        "expression_statement" => {
            // A top-level `namespace X { ... }` parses as an expression.
            if let Some(inner) = decl
                .named_child(0)
                .filter(|n| n.kind() == "internal_module")
            {
                declaration(inner, outer, start, src, items);
            } else if decl == outer {
                match suite_callee(decl, src) {
                    Some(_) => push_suite(decl, start, src, items),
                    None => push_statement(items, statement_name(decl, src), start, outer),
                }
            }
        }
        "if_statement" | "try_statement" if decl == outer => {
            blocks(decl, "", src, items, 1);
        }
        "ambient_declaration" => {
            // `declare function f(): void;`, `declare module "x" { ... }`.
            if let Some(inner) = named_children(decl).into_iter().next() {
                declaration(inner, outer, start, src, items);
            }
        }
        _ => {}
    }
}

/// The functions and classes nested in a top-level `if` / `else` or `try` /
/// `catch` / `finally` block, each named after its block (`if (DEBUG)/f`,
/// `try/catch/g`), so wrapping a function in a block or unwrapping it is a
/// rename of the same function, not a delete and an add. `scope` is the
/// enclosing blocks' label ("" at top level).
fn blocks(stmt: Node, scope: &str, src: &str, items: &mut Vec<Item>, depth: usize) {
    if depth > MAX_BLOCK_DEPTH {
        return;
    }
    let field = |f: &str| stmt.child_by_field_name(f);
    match stmt.kind() {
        "if_statement" => {
            let Some(cond) = field("condition") else {
                return;
            };
            let this = block_scope(scope, &format!("if {}", text(cond, src)));
            if let Some(b) = field("consequence") {
                block(b, &this, src, items, depth);
            }
            // `else { ... }` or `else if (...) { ... }`.
            let alt = field("alternative").and_then(|e| e.named_children(&mut e.walk()).find(|c| c.kind() != "comment"));
            if let Some(alt) = alt {
                let scope = block_scope(&this, "else");
                match alt.kind() {
                    "if_statement" => blocks(alt, &scope, src, items, depth + 1),
                    _ => block(alt, &scope, src, items, depth),
                }
            }
        }
        "try_statement" => {
            let this = block_scope(scope, "try");
            if let Some(b) = field("body") {
                block(b, &this, src, items, depth);
            }
            for (f, label) in [("handler", "catch"), ("finalizer", "finally")] {
                if let Some(b) = field(f).and_then(|c| c.child_by_field_name("body")) {
                    block(b, &block_scope(&this, label), src, items, depth);
                }
            }
        }
        _ => {}
    }
}

/// The functions, classes and types of one `{ ... }` block, named
/// `scope/name`; nested `if` and `try` statements and bare blocks recurse.
/// Anything else stays in the gaps.
fn block(body: Node, scope: &str, src: &str, items: &mut Vec<Item>, depth: usize) {
    if body.kind() != "statement_block" {
        return;
    }
    let children = named_children(body);
    for (i, node) in children.iter().enumerate() {
        match node.kind() {
            "if_statement" | "try_statement" => {
                blocks(*node, scope, src, items, depth + 1);
                continue;
            }
            "statement_block" => {
                if depth < MAX_BLOCK_DEPTH {
                    block(*node, &block_scope(scope, BARE_BLOCK), src, items, depth + 1);
                }
                continue;
            }
            "expression_statement" => {
                if let Some((body, label)) = iife(*node, src) {
                    if depth < MAX_BLOCK_DEPTH {
                        block(body, &block_scope(scope, &label), src, items, depth + 1);
                    }
                    continue;
                }
            }
            _ => {}
        }
        let start = leading_start(&children, i, src);
        if !owns_lines(src, start, node.end_byte()) {
            continue;
        }
        let mut found = Vec::new();
        declaration(*node, *node, start, src, &mut found);
        // Functions, classes and types (`interface Window`, `namespace
        // NodeJS`), but not ambient modules: a quoted name may hold a `/`.
        let definition = found.first().is_some_and(|f| match f.kind {
            EntityKind::Function | EntityKind::Class => true,
            EntityKind::Type => !f.name.starts_with(['"', '\'', '`']),
            _ => false,
        });
        if definition {
            items.extend(found.into_iter().map(|f| Item {
                name: in_block(scope, &f.name),
                ..f
            }));
        }
    }
}

/// Split an interface, an object type alias (`type X = { ... }`) or an enum
/// into a header and one member entity per property, method, call, construct
/// or index signature, or enum member, as [`push_class`] does for a class:
/// so two sides adding fields to one interface merge member by member.
/// Returns false, pushing nothing, when the body can't be split safely and
/// the type must stay one [`EntityKind::Type`] entity:
///
/// - it has no members, or a member shares a line with another node;
/// - a member name holds `.`, `/` or `#` (the key separators), unless it is
///   computed from a member expression ([`computed_key`]) or is a
///   dotted string ([`dotted_name`]), not alone in the type, and every other
///   member is clear ([`is_clear`]);
/// - an enum member has no initializer: its value is implicit, so members
///   added by both sides would shift each other's values. Kept whole, both
///   sides adding members conflicts as a line merge does.
///
/// A type split in one version and whole in another falls back to lines
/// (see [`kind_changed`]).
fn push_type_members(
    decl: Node,
    name: &str,
    start: usize,
    end: usize,
    src: &str,
    items: &mut Vec<Item>,
) -> bool {
    let body = match decl.kind() {
        "interface_declaration" | "enum_declaration" => decl.child_by_field_name("body"),
        _ => decl
            .child_by_field_name("value")
            .filter(|v| v.kind() == "object_type"),
    };
    let Some(body) = body else {
        return false;
    };
    let members = named_children(body);
    // A dotted name splits the type only if every member is clear.
    if KeepWhole::keeps(name) || dotted_keeps_whole(&members, src) {
        return false;
    }
    let mut split = 0;
    for m in &members {
        if m.kind() == "comment" {
            continue;
        }
        let Some(m_name) = type_member_name(*m, src) else {
            return false;
        };
        if !is_readable(&m_name) {
            return false;
        }
        if !owns_member_lines(src, m.start_byte(), m.end_byte()) {
            return false;
        }
        split += 1;
    }
    if split == 0 {
        return false;
    }
    let before = items.len();
    push_class(items, name, start, end, &members, src, type_member_name);
    // A member owns the `,` that ends it (enum members, comma-separated
    // signatures), as it owns a `;`.
    let bytes = src.as_bytes();
    for item in items.iter_mut().skip(before + 1) {
        item.end = past(bytes, item.end, b',');
    }
    true
}

/// Whether a member name can be part of a key: it holds no key separator.
fn is_readable(name: &str) -> bool {
    !name.is_empty() && !name.contains(['.', '/', '#'])
}

/// The key of a computed name that is a plain member expression, from its
/// [`canonical_name`]: `[A.b]` is `[A%2Eb]`, so that the dot is no key
/// separator. `None` for any other name (`[a?.b]`, `[1.5]`, `['a.b']`).
fn computed_key(canonical: &str) -> Option<String> {
    let path = canonical.strip_prefix('[')?.strip_suffix(']')?;
    // `\u0061` is another spelling of `a`: no backslash.
    let is_name = |part: &str| {
        !part.starts_with(|c: char| c.is_numeric())
            && !part.is_empty()
            && (part.chars()).all(|c| c.is_alphanumeric() || c == '_' || c == '$')
    };
    (path.contains('.') && path.split('.').all(is_name))
        .then(|| format!("[{}]", path.replace('.', "%2E")))
}

/// The key of the name in `member`'s field `field`: one for all spellings of
/// a name that is surely known. `k`, `'k'`, `"k"` and `['k']` are `k`, `[1]`
/// and `0x1` are `1`, and a name with any other character is in single quotes:
/// `'a-b'`. Any other name is as it is written, but one for all spellings of a
/// computed name ([`canonical_name`]): `[ KEY ]` is `[KEY]`.
fn name_key(member: Node, field: &str, src: &str) -> Option<String> {
    key_of_name(member.child_by_field_name(field)?, src)
}

/// [`name_key`] of the name node itself.
fn key_of_name(name: Node, src: &str) -> Option<String> {
    let canonical = || Some(canonical_name(name, src).into_owned());
    let is_computed = name.kind() == "computed_property_name";
    // Most names are plain. One with an escape stays apart: `'\x6b'` and `k`
    // added at two places are two overloads (tests/doubled_members_ecma.rs),
    // and at one place a conflict (`escaped_adds`).
    // In brackets it doesn't: `['\x6b']` and `['k']` are one canonical name.
    if name.kind() == "property_identifier" || !is_computed && text(name, src).contains('\\') {
        return canonical();
    }
    let Some(known) = known_member_name(name, src) else {
        return canonical();
    };
    // In a class, `'constructor'() {}` is the constructor, but
    // `['constructor']() {}` a method.
    let is_method = known == "constructor"
        && is_computed
        && (name.parent().and_then(|member| member.parent()))
            .is_some_and(|p| p.kind() == "class_body");
    // Between bare quotes these would read as an escape, or break the line.
    let needs_escape = |c: char| c == '\\' || c.is_control() && c != '\t';
    if is_method || known.contains(needs_escape) {
        return canonical();
    }
    let in_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let is_word = !known.is_empty() && known.chars().all(in_word);
    Some(if is_word {
        known.into_owned()
    } else {
        format!("'{known}'")
    })
}

/// The name of an interface, object type or enum member
/// ([`push_type_members`]), `None` for a node that is not one, or for an
/// enum member without an initializer. Signatures without a name get a stable synthetic one: `()`
/// for a call signature, `new()` for a construct signature, `[K]` for an
/// index signature with key type `K` (`[mapped]` for a mapped type clause).
/// `[A['b']]`, whose key is `[A.b]`, is written without a dot, so it still
/// splits its type: with the dot, a key separator, written `%2E`.
fn type_member_name(member: Node, src: &str) -> Option<String> {
    let undotted = |key: String| {
        let (accessor, name) = split_accessor(&key);
        if let Some(name) = computed_key(name) {
            return format!("{accessor}{name}");
        }
        match field_text(member, "name", src) {
            Some(written) if !written.contains('.') => {
                format!("{accessor}{}", bare_dotted(name.replace('.', "%2E")))
            }
            _ => key,
        }
    };
    match member.kind() {
        "property_signature" => {
            dotted_name(member, src).or_else(|| name_key(member, "name", src).map(undotted))
        }
        "method_signature" => member_name(member, src).map(undotted),
        "call_signature" => Some("()".to_string()),
        "construct_signature" => Some("new()".to_string()),
        "index_signature" => {
            let key = member.child_by_field_name("index_type");
            Some(key.map_or_else(
                || "[mapped]".to_string(),
                |t| {
                    let words: Vec<&str> = text(t, src).split_whitespace().collect();
                    format!("[{}]", words.join(" "))
                },
            ))
        }
        "enum_assignment" => name_key(member, "name", src).map(undotted),
        _ => None,
    }
}

/// `get x` as `get ` and `x`; any other key has no accessor.
fn split_accessor(key: &str) -> (&str, &str) {
    let at = ["get ", "set "].iter().find(|a| key.starts_with(**a));
    key.split_at(at.map_or(0, |a| a.len()))
}

/// The name key `key`, its dots written `%2E`, without the quotes that
/// [`dotted_name`] leaves out too: `'a%2Eb'` is `a%2Eb`.
pub(super) fn bare_dotted(key: String) -> String {
    let inner = key.strip_prefix('\'').and_then(|k| k.strip_suffix('\''));
    match inner {
        Some(i) if i.contains("%2E") && is_plain(&i.replace("%2E", ".")) => i.to_string(),
        _ => key,
    }
}

/// The characters of a plain property name in a type with a dotted one.
fn is_plain(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_$-.".contains(&b))
}

/// The key of a property named by a plain dotted string (`'a.b'`, `"a.b"` or
/// `['a.b']`): one for all its spellings, with each dot, a key separator,
/// written `%2E`. `None` for any other member.
fn dotted_name(member: Node, src: &str) -> Option<String> {
    if member.kind() != "property_signature" {
        return None;
    }
    let mut name = member.child_by_field_name("name")?;
    if name.kind() == "computed_property_name" {
        name = computed_expression(name)?;
    }
    if name.kind() != "string" {
        return None;
    }
    let quoted = text(name, src);
    let inner = quoted.get(1..quoted.len().checked_sub(1)?)?;
    (is_plain(inner) && inner.contains('.')).then(|| inner.replace('.', "%2E"))
}

/// Whether `member` is a property on lines of its own, named by a dotted
/// string ([`dotted_name`]) or by a plain identifier or string. Methods,
/// accessors, call, construct and index signatures, computed names, numbers
/// and escapes are not clear.
fn is_clear(member: Node, src: &str) -> bool {
    if member.kind() != "property_signature"
        || !owns_member_lines(src, member.start_byte(), member.end_byte())
    {
        return false;
    }
    dotted_name(member, src).is_some()
        || member.child_by_field_name("name").is_some_and(|name| {
            let written = text(name, src);
            match name.kind() {
                "property_identifier" => is_plain(written),
                "string" => written
                    .get(1..written.len().saturating_sub(1))
                    .is_some_and(is_plain),
                _ => false,
            }
        })
}

thread_local! {
    static KEEP_WHOLE: std::cell::RefCell<Option<HashSet<String>>> =
        const { std::cell::RefCell::new(None) };
}

/// While one lives, parses on its thread keep every type it names whole
/// ([`types_kept_whole`]).
pub(crate) struct KeepWhole(Option<HashSet<String>>);

impl KeepWhole {
    pub(crate) fn new(names: HashSet<String>) -> Self {
        KeepWhole(KEEP_WHOLE.with(|k| k.replace(Some(names))))
    }

    pub(crate) fn active() -> bool {
        KEEP_WHOLE.with(|k| k.borrow().is_some())
    }

    fn keeps(name: &str) -> bool {
        KEEP_WHOLE.with(|k| {
            let names = k.borrow();
            names.as_ref().is_some_and(|names| names.contains(name))
        })
    }
}

impl Drop for KeepWhole {
    fn drop(&mut self) {
        KEEP_WHOLE.with(|k| *k.borrow_mut() = self.0.take());
    }
}

/// Whether `members` hold a dotted name that must not split their type: one
/// of them is not clear ([`is_clear`]), or the dotted name is the only member.
fn dotted_keeps_whole(members: &[Node], src: &str) -> bool {
    let members = || members.iter().filter(|m| m.kind() != "comment");
    members().any(|m| dotted_name(*m, src).is_some())
        && (members().count() < 2 || !members().all(|m| is_clear(*m, src)))
}

/// The declarations of one type name in one version.
#[derive(Default)]
struct Declared {
    count: usize,
    dotted: bool,
    unclear: bool,
    /// A member keeps the type whole ([`push_type_members`]): its name can't be
    /// part of a key, or it shares a line in a type of several lines. A type
    /// on one line is only laid out in another way.
    indivisible: bool,
    keys: HashSet<String>,
    /// The members that are not clear ([`is_clear`]).
    unclear_keys: HashSet<String>,
    /// The key and the text of each member, in order.
    members: Vec<(String, String)>,
    /// The line each member starts on.
    rows: Vec<usize>,
    /// The enum members without an initializer.
    implicit: HashSet<String>,
    /// Where the value of each enum member counts from, in each declaration.
    starts: HashMap<String, Vec<Start>>,
}

/// Where the value of an enum member counts from.
#[derive(Clone)]
struct Start {
    /// The nearest member with an initializer, from the member itself back;
    /// `None` if the count starts at the top of the enum.
    key: Option<String>,
    /// That initializer, `0` at the top.
    value: String,
    /// How many members further the member stands.
    offset: usize,
}

impl Start {
    /// Whether two versions count a member from one place, or give it one
    /// value. A member without an initializer more or less in between is no
    /// other place: two adds to a plain enum must not conflict.
    fn same(&self, other: &Start) -> bool {
        self.key == other.key || (&self.value, self.offset) == (&other.value, other.offset)
    }
}

fn declared(root: Node, src: &str) -> HashMap<String, Declared> {
    declared_as(root, src, |_, name| Some(name.to_string()))
}

/// The declarations under `root` by the key that `key` gives each from its
/// node and name; without those it gives none.
fn declared_as(
    root: Node,
    src: &str,
    key: impl Fn(Node, &str) -> Option<String>,
) -> HashMap<String, Declared> {
    let mut out: HashMap<String, Declared> = HashMap::new();
    let mut work = vec![root];
    while let Some(node) = work.pop() {
        work.extend(named_children(node));
        let body = match node.kind() {
            "interface_declaration" | "enum_declaration" => node.child_by_field_name("body"),
            "type_alias_declaration" => node
                .child_by_field_name("value")
                .filter(|v| v.kind() == "object_type"),
            _ => continue,
        };
        let Some(name) = field_text(node, "name", src).and_then(|name| key(node, name)) else {
            continue;
        };
        let entry = out.entry(name).or_default();
        entry.count += 1;
        let mut members = body.map(named_children).unwrap_or_default();
        members.retain(|m| m.kind() != "comment");
        let kept = dotted_keeps_whole(&members, src);
        let lines = text(node, src).contains('\n');
        let in_enum = node.kind() == "enum_declaration";
        entry.unclear |= members.is_empty() || kept;
        entry.indivisible |= kept;
        let mut start = Start {
            key: None,
            value: "0".to_string(),
            offset: 0,
        };
        for m in members {
            let dotted = dotted_name(m, src);
            entry.dotted |= dotted.is_some();
            let key = type_member_name(m, src);
            let implicit = in_enum && m.kind() != "enum_assignment";
            entry.indivisible |= !key.as_deref().is_some_and(is_readable)
                || (lines && !owns_member_lines(src, m.start_byte(), m.end_byte()));
            let written = text(m, src).to_string();
            // An enum member has one key with and without an initializer.
            let key = key.or_else(|| key_of_name(m, src).filter(|_| implicit));
            // One key, whether or not the dot is written: `[f().b]`, `[f()['b']]`.
            let key = key.map_or_else(|| written.clone(), |k| {
                let (accessor, name) = split_accessor(&k);
                format!("{accessor}{}", bare_dotted(name.replace('.', "%2E")))
            });
            if !is_clear(m, src) {
                entry.unclear = true;
                entry.unclear_keys.insert(key.clone());
            }
            if implicit {
                entry.implicit.insert(key.clone());
            }
            if in_enum {
                if !implicit {
                    start = Start {
                        key: Some(key.clone()),
                        value: field_text(m, "value", src).unwrap_or_default().to_string(),
                        offset: 0,
                    };
                }
                let starts = entry.starts.entry(key.clone()).or_default();
                starts.push(start.clone());
                start.offset += 1;
            }
            entry.members.push((key, written));
            entry.rows.push(m.start_position().row);
            let key = dotted.or_else(|| name_key(m, "name", src));
            entry.keys.extend(key);
        }
    }
    out
}

/// The names of the types in `versions` (base, ours, theirs) that must stay
/// whole in all of them, so that each is one unit everywhere: a type split in
/// one version and whole in another pairs with nothing, and what a side added
/// to it then lands outside its braces. `entities` are those of `versions`.
///
/// - A type that a member keeps whole in one version
///   ([`Declared::indivisible`]) and that another version declares too.
/// - Every type with a dotted member name, if they must
///   ([`dotted_must_stay_whole`]).
pub(crate) fn types_kept_whole(
    versions: [(Node, &str); 3],
    entities: [&[Entity]; 3],
) -> HashSet<String> {
    let dotted = entities
        .iter()
        .any(|v| v.iter().any(|e| e.name.contains("%2E")));
    if !dotted && !kind_changed(&entities) {
        return HashSet::new();
    }
    let all = versions.map(|(root, src)| declared(root, src));
    let mut out: HashSet<String> = HashSet::new();
    if dotted && dotted_must_stay_whole(&all) {
        let dotted = all.iter().flatten().filter(|(_, d)| d.dotted);
        out.extend(dotted.map(|(name, _)| name.clone()));
    }
    for (name, _) in all.iter().flatten().filter(|(_, d)| d.indivisible) {
        if all.iter().filter(|v| v.contains_key(name)).count() > 1 {
            out.insert(name.clone());
        }
    }
    out
}

/// The types with a member that can keep them whole
/// ([`Declared::indivisible`], or a dotted name) in which the two sides change one member in ways
/// that git's line merge of the whole type can miss, so they must conflict:
/// see [`rival_edits`], [`rival_dotted_adds`], [`shifted_value`] and
/// [`rival_starts`].
pub(crate) fn rival_types(versions: [(Node, &str); 3]) -> HashSet<String> {
    rivals_of(versions.map(|(root, src)| declared(root, src)))
}

/// Whether one of the enums in `keys`, by node id per version with one key for
/// the same enum, must conflict as [`rival_types`] does. Another indentation
/// alone is no change: a side can wrap an enum in a scope.
pub(crate) fn rival_enums(
    versions: [(Node, &str); 3],
    keys: [&HashMap<usize, String>; 3],
) -> bool {
    let all = [0, 1, 2].map(|v| {
        let (root, src) = versions[v];
        let mut enums = declared_as(root, src, |node, _| keys[v].get(&node.id()).cloned());
        for d in enums.values_mut() {
            for (_, text) in &mut d.members {
                *text = unindented(text);
            }
            for start in d.starts.values_mut().flatten() {
                start.value = unindented(&start.value);
            }
        }
        enums
    });
    !rivals_of(all).is_empty()
}

fn rivals_of([base, ours, theirs]: [HashMap<String, Declared>; 3]) -> HashSet<String> {
    let mut out = HashSet::new();
    for (name, b) in base {
        let (Some(o), Some(t)) = (ours.get(&name), theirs.get(&name)) else {
            continue;
        };
        if rival(&b, o, t) {
            out.insert(name);
        }
    }
    out
}

/// [`rival_enums`] for the one enum that is the node of each version. Its name
/// can differ.
pub(crate) fn rival_enum(versions: [(Node, &str); 3]) -> bool {
    let keys = versions.map(|(node, _)| HashMap::from([(node.id(), String::new())]));
    rival_enums(versions, keys.each_ref())
}

/// `text` without the whitespace that its lines begin and end with. As it is
/// if that can be part of a string: with a template, or a line ending in `\`.
pub(crate) fn unindented(text: &str) -> String {
    if text.contains('`') || text.lines().any(|l| l.ends_with('\\')) {
        return text.to_string();
    }
    text.lines().map(str::trim).collect::<Vec<_>>().join("\n")
}

fn rival(b: &Declared, o: &Declared, t: &Declared) -> bool {
    // A dotted name can keep the type whole ([`dotted_must_stay_whole`])
    // though no version is indivisible alone.
    [b, o, t].iter().any(|d| d.indivisible || d.dotted)
        && (rival_edits(b, o, t)
            || rival_edits(b, t, o)
            || rival_dotted_adds(b, o, t)
            || rival_dotted_adds(b, t, o)
            || shifted_value(b, o, t)
            || shifted_value(b, t, o)
            || rival_starts(b, o, t))
}

/// Whether `one` and `other` both add a member with one key, not the same text
/// at the same place, or `one` deletes or edits a member that `other` moves or
/// changes in another way, or they move one member to different places.
fn rival_edits(base: &Declared, one: &Declared, other: &Declared) -> bool {
    // Per key: its texts, the key before its first one, and where that is.
    type Member<'a> = (Vec<&'a str>, Option<&'a str>, usize);
    fn index(d: &Declared) -> HashMap<&str, Member<'_>> {
        let mut out: HashMap<&str, Member> = HashMap::new();
        for (i, (key, text)) in d.members.iter().enumerate() {
            let before = i.checked_sub(1).map(|p| d.members[p].0.as_str());
            out.entry(key).or_insert((Vec::new(), before, i)).0.push(text);
        }
        out
    }
    let [b, o, t] = [base, one, other].map(index);
    // Whether `key` stands on another side of a member in `x` than in `y`.
    fn moved(x: &HashMap<&str, Member>, y: &HashMap<&str, Member>, key: &str) -> bool {
        let (Some(was), Some(is)) = (x.get(key), y.get(key)) else {
            return false;
        };
        x.iter().any(|(k, from)| {
            let to = y.get(k);
            *k != key && to.is_some_and(|to| (from.2 < was.2) != (to.2 < is.2))
        })
    }
    // Moved by both sides, to two places: a line merge can keep both copies.
    let moved_apart = |key: &str| moved(&b, &o, key) && moved(&b, &t, key) && moved(&o, &t, key);
    let added_twice = o.iter().any(|(key, (texts, before, _))| {
        let same = |t: &Member| t.0 == *texts && t.1 == *before;
        !b.contains_key(key) && t.get(key).is_some_and(|t| !same(t))
    });
    added_twice
        || (b.iter())
            .any(|(key, was)| {
                let (is_o, is_t) = (o.get(key).map(|m| &m.0), t.get(key).map(|m| &m.0));
                let clash = is_t != Some(&was.0) && is_t != is_o;
                moved_apart(key) || is_o != Some(&was.0) && (clash || moved(&b, &t, key))
            })
}

/// Whether `one` adds an enum member without an initializer, or drops one,
/// and `other` changes what its value counts from: the member of base before
/// it, what follows that member, or the value that it counts from in turn
/// ([`counts_from`], or [`cut_off`] if that one is new too). A comment between
/// the two hides this from git's line merge, and the value in the merge would
/// be that of neither side.
fn shifted_value(base: &Declared, one: &Declared, other: &Declared) -> bool {
    // Without the members that `one` drops: nothing counts from them.
    let kept = |d: &Declared| {
        let gone = |k: &String| {
            let has = |d: &Declared| d.members.iter().any(|(m, _)| m == k);
            has(base) && !has(one)
        };
        Declared {
            members: (d.members.iter().filter(|(k, _)| !gone(k)).cloned()).collect(),
            implicit: d.implicit.clone(),
            ..Declared::default()
        }
    };
    if one.implicit.is_subset(&base.implicit) {
        return false;
    }
    let (base, other) = (&kept(base), &kept(other));
    let at = |d: &Declared, key: &str| d.members.iter().position(|(k, _)| k == key);
    // The text of `key`, and the key after it; for `None`, the first key.
    fn after(d: &Declared, at: Option<usize>) -> (Option<&str>, Option<&str>) {
        let next = d.members.get(at.map_or(0, |i| i + 1));
        let text = at.and_then(|i| d.members.get(i)).map(|(_, text)| text.as_str());
        (text, next.map(|(key, _)| key.as_str()))
    }
    (one.members.iter().enumerate())
        .filter(|(_, (key, _))| one.implicit.contains(key) && !base.implicit.contains(key))
        .any(|(i, _)| {
            // `one`'s own new members in between count too, up to one with a
            // value.
            for (key, _) in one.members[..i].iter().rev() {
                if let Some(was) = at(base, key) {
                    let is = at(other, key);
                    return is.is_none()
                        || after(base, Some(was)) != after(other, is)
                        || one.implicit.contains(key) && counts_from(base, one, other, key);
                }
                if !one.implicit.contains(key) {
                    return cut_off(base, one, other, i);
                }
            }
            after(base, None) != after(other, None)
        })
}

/// Whether `other` puts a member where `one` has the new ones that end in its
/// member `i`, which counts from a new one with a value: it can land between
/// the two. Only if a line of something else, say a comment, stands between
/// them: what `one` adds in one piece stays in one piece.
fn cut_off(base: &Declared, one: &Declared, other: &Declared, i: usize) -> bool {
    let new = &one.members[..i];
    let start = (new.iter().rposition(|(k, _)| !one.implicit.contains(k))).unwrap_or(0);
    if (one.rows[start..=i].windows(2)).all(|w| w[1] <= w[0] + 1) {
        return false;
    }
    let has = |d: &Declared, key: &str| d.members.iter().any(|(k, _)| k == key);
    // The key after the last of `new` that `d` has, or its first key, leaving
    // out what `other` deletes. A start that both sides add is no change.
    let next = |d: &Declared| {
        let kept = |k: &&str| has(d, k) && has(other, k);
        let before = new.iter().rev().map(|(k, _)| k.as_str()).find(kept);
        let mut keys = d.members.iter().map(|(k, _)| k.as_str()).filter(kept);
        if before.is_some() {
            keys.find(|k| Some(*k) == before);
        }
        keys.next().map(str::to_string)
    };
    next(other) != next(base)
}

/// Whether `other` changes the value that the member `key`, without one in
/// `one`, counts from there: that of the nearest member before it with an
/// initializer. Another member without one in between moves the count of all
/// that follow it, and is no change.
fn counts_from(base: &Declared, one: &Declared, other: &Declared, key: &str) -> bool {
    let at = |d: &Declared, key: &str| d.members.iter().position(|(k, _)| k == key);
    let before = |d: &Declared| at(d, key).unwrap_or(0);
    let valued = (one.members[..before(one)].iter()).rposition(|(k, _)| !one.implicit.contains(k));
    // Where the count starts in `one`, or the member of base before that if
    // the start is new: what stands before it does not matter.
    let stop = valued
        .and_then(|v| (one.members[..=v].iter().rev()).find(|(k, _)| at(base, k).is_some()))
        .map(|(k, _)| k.as_str());
    let starts = valued.map(|v| one.members[v].0.as_str()) == stop;
    let source = |d: &Declared| {
        (d.members[..before(d)].iter().rev())
            .find(|(k, _)| !d.implicit.contains(k) || Some(k.as_str()) == stop)
            .map(|(k, text)| (k.clone(), starts.then(|| text.clone())))
    };
    let is = source(other);
    // The same change on both sides is no clash.
    is != source(base) && is != source(one)
}

/// Whether both sides make an old enum member without an initializer count from
/// another place than in base, and not from the same one: the merge can only
/// keep the value of one side. An edit of the member that it counted from is no
/// other place: a new start of the other side cuts the count off from it.
fn rival_starts(base: &Declared, ours: &Declared, theirs: &Declared) -> bool {
    base.starts.iter().any(|(key, was)| {
        let (Some(o), Some(t)) = (ours.starts.get(key), theirs.starts.get(key)) else {
            return false;
        };
        let counts = |s: &Start| s.key.as_ref() != Some(key);
        was.iter().zip(o).zip(t).any(|((was, o), t)| {
            counts(o) && counts(t) && !o.same(was) && !t.same(was) && !o.same(t)
        })
    })
}

/// Whether `one` adds a property named by a dotted string and `other` a member
/// that is not clear ([`is_clear`]): `['a.b']` and `[KEY]` may be one name.
/// Not if a name keeps the type whole in base or `other` too, or is a member
/// expression there: git's line merge decides then.
fn rival_dotted_adds(base: &Declared, one: &Declared, other: &Declared) -> bool {
    let plain = |k: &String| is_readable(k) && !k.contains("%2E");
    one.dotted
        && !base.dotted
        && !base.indivisible
        && base.unclear_keys.iter().all(plain)
        && (other.unclear_keys.iter()).any(|k| plain(k) && !base.unclear_keys.contains(k))
}

/// Whether the types with a dotted member name in `versions` (base, ours,
/// theirs) must stay whole in all of them. A version alone splits such a
/// type when its own members are clear; the versions together may not when,
/// for a name that has a dotted member in one of them:
///
/// - a version lacks the type (renamed, or new) or declares it twice;
/// - a version has a member that is not clear ([`is_clear`]);
/// - both sides removed one member of base: rival renames.
fn dotted_must_stay_whole(all: &[HashMap<String, Declared>; 3]) -> bool {
    let [base, ours, theirs] = all;
    all.iter()
        .flat_map(|v| v.iter())
        .filter(|(_, d)| d.dotted)
        .any(|(name, _)| {
            let (Some(b), Some(o), Some(t)) = (base.get(name), ours.get(name), theirs.get(name))
            else {
                return true;
            };
            [b, o, t].iter().any(|d| d.count > 1 || d.unclear)
                || b.keys
                    .iter()
                    .any(|k| !o.keys.contains(k) && !t.keys.contains(k))
        })
}

/// Whether `start..end` starts its line and only whitespace, after an
/// optional `;` or `,`, follows it on its last line.
fn owns_member_lines(src: &str, start: usize, end: usize) -> bool {
    let bytes = src.as_bytes();
    let end = past(bytes, past(bytes, end, b';'), b',');
    owns_lines(src, start, end)
}

/// `pos` moved past a `sep` that follows it on the same line, after spaces
/// or tabs.
fn past(bytes: &[u8], pos: usize, sep: u8) -> usize {
    let mut e = pos;
    while e < bytes.len() && matches!(bytes[e], b' ' | b'\t') {
        e += 1;
    }
    if bytes.get(e) == Some(&sep) {
        e + 1
    } else {
        pos
    }
}

/// Safety net for [`push_type_members`]: whether a name is a split type
/// ([`EntityKind::Class`]) in one of `versions` and a whole one
/// ([`EntityKind::Type`]) in another, say an enum that gained a member
/// without an initializer. The merge can't pair the two, so it falls back.
///
/// Likewise a test suite split into its cases in one version and one
/// [`EntityKind::Statement`] in another ([`push_suite`]), say when one side
/// adds the first case or a duplicate one.
fn kind_changed(versions: &[&[Entity]]) -> bool {
    // Per version, each name's (is a class, is a type, is a statement): a
    // class and a namespace may share a name, so compare the triples, not
    // single kinds.
    let mut first: HashMap<&str, (bool, bool, bool)> = HashMap::new();
    for v in versions {
        let mut kinds: HashMap<&str, (bool, bool, bool)> = HashMap::new();
        for e in v.iter() {
            let k = kinds.entry(e.name.as_str()).or_default();
            match e.kind {
                EntityKind::Class => k.0 = true,
                EntityKind::Type => k.1 = true,
                EntityKind::Statement => k.2 = true,
                _ => {}
            }
        }
        for (name, k) in kinds {
            if k == (false, false, false) {
                continue;
            }
            if *first.entry(name).or_insert(k) != k {
                return true;
            }
        }
    }
    false
}

/// Whether a name is a split test suite ([`EntityKind::Class`]) in one of
/// `versions` and one [`EntityKind::Statement`] in another
/// ([`push_suite`]): one side added a duplicate case, say, or renamed one
/// away. The units can't pair, so the line merge decides.
fn suite_form_changed(versions: &[&[Entity]]) -> bool {
    let mut first: HashMap<&str, EntityKind> = HashMap::new();
    for v in versions {
        for e in v.iter() {
            if !matches!(e.kind, EntityKind::Class | EntityKind::Statement) {
                continue;
            }
            if *first.entry(e.name.as_str()).or_insert(e.kind) != e.kind {
                return true;
            }
        }
    }
    false
}

/// Display label of a class or type entity whose source is `text`
/// ([`LanguagePack::container_label`]): `interface` or `enum` for a TS
/// interface or enum, whether [`push_type_members`] split it (a
/// [`EntityKind::Class`] header) or kept it whole ([`EntityKind::Type`]);
/// `type` for a split object type alias. `None` for anything else (a class,
/// a namespace, an ambient module), which keeps its kind's label. Reads the
/// first keyword past leading comments and modifiers (`export`, `default`,
/// `declare`, `const`, `abstract`).
fn container_label(kind: EntityKind, text: &str) -> Option<&'static str> {
    if !matches!(kind, EntityKind::Class | EntityKind::Type) {
        return None;
    }
    // A test suite split into its cases ([`push_suite`]).
    if kind == EntityKind::Class && test_call_label(text) == Some("suite") {
        return Some("suite");
    }
    let mut rest = text;
    loop {
        rest = rest.trim_start();
        if let Some(r) = rest.strip_prefix("//") {
            rest = r.split_once('\n').map_or("", |(_, r)| r);
        } else if let Some(r) = rest.strip_prefix("/*") {
            rest = r.split_once("*/")?.1;
        } else {
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$'))
                .unwrap_or(rest.len());
            let (word, r) = rest.split_at(end);
            match word {
                "export" | "default" | "declare" | "const" | "abstract" => rest = r,
                "interface" => return Some("interface"),
                "enum" => return Some("enum"),
                // A whole alias is already a `type`.
                "type" if kind == EntityKind::Class => return Some("type"),
                _ => return None,
            }
        }
    }
}

/// `text` past leading whitespace and `//` or `/* */` comments; `None` for
/// an unterminated block comment.
fn skip_comments(mut rest: &str) -> Option<&str> {
    loop {
        rest = rest.trim_start();
        if let Some(r) = rest.strip_prefix("//") {
            rest = r.split_once('\n').map_or("", |(_, r)| r);
        } else if let Some(r) = rest.strip_prefix("/*") {
            rest = r.split_once("*/")?.1;
        } else {
            return Some(rest);
        }
    }
}

/// Display label of a member whose source is `text`
/// ([`LanguagePack::member_label`]) in a container labelled `container`:
/// `member` for an enum member; for an interface or object type member,
/// `method` for a method, call or construct signature (and accessors) and
/// `field` for a property or index signature, `member` when the text reads
/// as neither. `None` for any other container (class members keep
/// `method`).
fn member_label(container: &str, text: &str) -> Option<&'static str> {
    match container {
        "enum" => return Some("member"),
        "suite" => return test_call_label(text),
        "interface" | "type" => {}
        _ => return None,
    }
    Some(signature_label(text).unwrap_or("member"))
}

/// Display label of a test call's source `text` (past leading comments):
/// `suite` for a [`SUITES`] call, `case` for a [`CASES`] one, either
/// optionally `.only` or `.skip`. `None` for anything else.
fn test_call_label(text: &str) -> Option<&'static str> {
    let rest = skip_comments(text)?;
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$'))
        .unwrap_or(rest.len());
    let (callee, mut rest) = rest.split_at(end);
    if let Some(r) = rest.strip_prefix('.') {
        rest = r
            .strip_prefix("only")
            .or_else(|| r.strip_prefix("skip"))?;
    }
    if !rest.trim_start().starts_with('(') {
        return None;
    }
    if SUITES.contains(&callee) {
        Some("suite")
    } else if CASES.contains(&callee) {
        Some("case")
    } else {
        None
    }
}

/// Display name of an entity labelled `label` keyed `name`
/// ([`LanguagePack::display_name`]): a split suite or case's key with the
/// [`test_key`] escapes undone (a statement's `%23` and `%25` too) (`describe('%2Esend(body)')` reads
/// `describe('.send(body)')`). Every part of such a key is a test key, so
/// the whole name unescapes. `None` for any other entity or a name with
/// nothing escaped.
fn display_name(label: &str, name: &str) -> Option<String> {
    // A member with a dot in its name ([`dotted_name`], [`computed_key`],
    // [`type_member_name`]).
    if matches!(label, "field" | "member" | "method") && name.contains("%2E") {
        return Some(name.replace("%2E", "."));
    }
    if !matches!(label, "suite" | "case" | "stmt") || !name.contains('%') {
        return None;
    }
    Some(super::unescape_key(name))
}

/// `field` or `method` for an interface or object type member's source.
fn signature_label(text: &str) -> Option<&'static str> {
    let ident = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '$' || !c.is_ascii();
    let mut rest = skip_comments(text)?;
    // `readonly x`, `get x()`, `set x(v)`, `new ()`: a modifier only when
    // something other than `:`, `?`, `(` or `<` follows it.
    loop {
        let end = rest.find(|c: char| !ident(c)).unwrap_or(rest.len());
        let (word, r) = rest.split_at(end);
        let next = r.trim_start();
        match word {
            "new" if next.starts_with(['(', '<']) => return Some("method"),
            "readonly" | "get" | "set" if next.starts_with(|c: char| ident(c) || c == '[' || c == '\'' || c == '"') => {
                if word != "readonly" {
                    return Some("method");
                }
                rest = next;
            }
            _ => break,
        }
    }
    // The member's name: an identifier or number, a string, or a computed
    // `[...]` (an index signature or mapped clause when no `(` follows).
    let after = match rest.chars().next()? {
        '(' | '<' => return Some("method"),
        q @ ('\'' | '"') => {
            let body = &rest[1..];
            let mut esc = false;
            let close = body.char_indices().find_map(|(i, c)| {
                let hit = !esc && c == q;
                esc = !esc && c == '\\';
                hit.then_some(i)
            })?;
            &body[close + 1..]
        }
        '[' => {
            let mut depth = 0i32;
            let close = rest.char_indices().find_map(|(i, c)| {
                match c {
                    '[' => depth += 1,
                    ']' => depth -= 1,
                    _ => {}
                }
                (depth == 0).then_some(i)
            })?;
            &rest[close + 1..]
        }
        c if ident(c) => &rest[rest.find(|c: char| !ident(c)).unwrap_or(rest.len())..],
        _ => return None,
    };
    // `x?: T`, `x!: T`, a mapped clause's `]-?:` or `]+?:`.
    let after = after.trim_start();
    let after = after.strip_prefix(['-', '+']).unwrap_or(after);
    let after = after.strip_prefix(['?', '!']).unwrap_or(after).trim_start();
    match after.chars().next() {
        Some('(' | '<') => Some("method"),
        Some(':' | ';' | ',') | None => Some("field"),
        _ => None,
    }
}

/// The name of a class member that becomes its own entity, if it is one:
/// methods, and fields (`x = 1;`, `#x;`, `static y: T;`). Accessors are
/// prefixed (`get x`, `set x`) so a getter/setter pair keeps two distinct
/// identities.
fn member_name(member: Node, src: &str) -> Option<String> {
    match member.kind() {
        "method_definition" | "method_signature" | "abstract_method_signature" => {}
        // TypeScript `public_field_definition`, JavaScript `field_definition`.
        "public_field_definition" => return name_key(member, "name", src),
        "field_definition" => return name_key(member, "property", src),
        _ => return None,
    }
    let name = field_text(member, "name", src)?;
    let mut cursor = member.walk();
    let accessor = member
        .children(&mut cursor)
        .take_while(|c| c.kind() != "property_identifier" && text(*c, src) != name)
        .find(|c| matches!(c.kind(), "get" | "set"))
        .map(|c| c.kind());
    let key = name_key(member, "name", src)?;
    Some(match accessor {
        Some(a) => format!("{a} {key}"),
        None => key,
    })
}

/// The key of a top-level expression statement that merges as its own unit
/// ([`EntityKind::Statement`]), if it has a stable one:
///
/// - an assignment, by its target: `exports.version = ...` is
///   `exports.version =`, `module.exports.x += ...` is `module.exports.x +=`;
/// - a call whose first argument is a plain string, by callee and that
///   string: `describe('router', ...)` is `describe('router')`,
///   `app.get('/users', ...)` is `app.get('/users')`.
///
/// A call whose first argument is anything else (`app.use(logger)`) is
/// keyed by its callee alone (`app.use(…)`, [`CALLEE_GROUP`]), which only
/// the merge keeps, numbered by order. Anything else (`'use strict'`,
/// chained calls, calls without arguments) has no key and stays
/// interstitial.
fn statement_name(stmt: Node, src: &str) -> Option<String> {
    let expr = stmt.named_child(0)?;
    // A plain target or callee: an identifier or a property path, on one
    // line, with no call inside (`a().b` is not stable).
    let path = |n: Node| {
        matches!(
            n.kind(),
            "identifier" | "member_expression" | "subscript_expression"
        )
        .then(|| text(n, src))
        .filter(|t| !t.contains(['(', '\n']))
    };
    match expr.kind() {
        "assignment_expression" => {
            let left = path(expr.child_by_field_name("left")?)?;
            statement_key(&format!("{left} ="))
        }
        "augmented_assignment_expression" => {
            let left = path(expr.child_by_field_name("left")?)?;
            let op = text(expr.child_by_field_name("operator")?, src);
            statement_key(&format!("{left} {op}"))
        }
        "call_expression" => {
            let callee = path(expr.child_by_field_name("function")?)?;
            let first = expr.child_by_field_name("arguments")?.named_child(0)?;
            let plain = match first.kind() {
                "string" => true,
                "template_string" => named_children(first)
                    .iter()
                    .all(|c| c.kind() != "template_substitution"),
                _ => false,
            };
            if !plain {
                return statement_key(&format!("{callee}{CALLEE_GROUP}"));
            }
            let lit = text(first, src);
            let arg = lit.get(1..lit.len().checked_sub(1)?)?;
            statement_key(&format!("{callee}('{arg}')"))
        }
        _ => None,
    }
}

/// [`statement_name`] of a call that has a key of its own.
fn call_key(stmt: Node, src: &str) -> Option<String> {
    stmt.named_child(0).filter(|e| e.kind() == "call_expression")?;
    statement_name(stmt, src).filter(|key| !key.ends_with(CALLEE_GROUP))
}

/// Test-framework calls whose cases merge one by one (bead yonk-slg.63):
/// suites hold cases and other suites, `it` and friends are cases.
const SUITES: &[&str] = &["describe", "context", "suite"];
const CASES: &[&str] = &["it", "test", "specify"];

/// The callee of a test call statement (`describe(...)`, `it.only(...)`):
/// one of [`SUITES`] or [`CASES`], optionally with `.only` or `.skip`.
fn test_callee<'a>(stmt: Node, src: &'a str) -> Option<&'a str> {
    if stmt.kind() != "expression_statement" {
        return None;
    }
    let call = stmt.named_child(0).filter(|c| c.kind() == "call_expression")?;
    let callee = text(call.child_by_field_name("function")?, src);
    let base = match callee.split_once('.') {
        Some((base, "only" | "skip")) => base,
        Some(_) => return None,
        None => callee,
    };
    (SUITES.contains(&base) || CASES.contains(&base)).then_some(base)
}

/// The base callee of a suite call statement (`describe`, `context`,
/// `suite`), if `stmt` is one.
fn suite_callee<'a>(stmt: Node, src: &'a str) -> Option<&'a str> {
    test_callee(stmt, src).filter(|c| SUITES.contains(c))
}

/// The key of a test call statement as a suite or member name: its
/// [`statement_name`] (`it('sends a body')`), with `.` and `/` escaped so
/// it holds no key separator (`describe('%2Esend(body)')`). `None` for
/// anything but a test call whose first argument is a plain string.
fn test_key(stmt: Node, src: &str) -> Option<String> {
    test_callee(stmt, src)?;
    let key = statement_name(stmt, src)?;
    if key.ends_with(CALLEE_GROUP) {
        return None;
    }
    Some(key.replace('.', "%2E").replace('/', "%2F"))
}

/// The statements of a suite call's callback body (the last argument, a
/// function or an arrow function with a `{ ... }` body).
fn suite_body<'t>(stmt: Node<'t>, src: &str) -> Option<Vec<Node<'t>>> {
    suite_callee(stmt, src)?;
    let call = stmt.named_child(0)?;
    let args = named_children(call.child_by_field_name("arguments")?);
    let callback = args.last().filter(|a| {
        matches!(
            a.kind(),
            "function_expression" | "function" | "arrow_function"
        )
    })?;
    let body = callback
        .child_by_field_name("body")
        .filter(|b| b.kind() == "statement_block")?;
    Some(named_children(body))
}

/// Whether a suite's body can be split into its cases and nested suites:
/// at least one has a key, keys are unique within each suite, and each
/// keyed statement owns its lines. Nested suites are checked the same way
/// (one without cases is a plain member), up to [`MAX_CLASS_NESTING`].
fn splittable(body: &[Node], src: &str, depth: usize) -> bool {
    let mut seen = std::collections::HashSet::new();
    for node in body {
        let Some(key) = test_key(*node, src) else {
            continue;
        };
        if !seen.insert(key) || !owns_lines(src, node.start_byte(), node.end_byte()) {
            return false;
        }
        if let Some(inner) = nested_suite(*node, src) {
            if depth >= MAX_CLASS_NESTING || !splittable(&inner, src, depth + 1) {
                return false;
            }
        }
    }
    !seen.is_empty()
}

/// The body of a nested suite that has keyed members of its own.
fn nested_suite<'a>(node: Node<'a>, src: &str) -> Option<Vec<Node<'a>>> {
    suite_body(node, src).filter(|b| b.iter().any(|n| test_key(*n, src).is_some()))
}

/// A top-level suite call (`describe('res', function () { ... })`): a
/// [`EntityKind::Class`] whose members are its cases and nested suites,
/// keyed by callee and name (`describe('res').it('works')`), so two sides
/// adding different cases to one suite merge case by case. A suite that
/// can't be split safely ([`splittable`]) is one
/// [`EntityKind::Statement`], under the same name; [`kind_changed`] falls
/// back when the two forms meet.
fn push_suite(stmt: Node, start: usize, src: &str, items: &mut Vec<Item>) {
    let Some(name) = test_key(stmt, src) else {
        return push_statement(items, statement_name(stmt, src), start, stmt);
    };
    let body = suite_body(stmt, src).filter(|b| splittable(b, src, 1));
    let Some(body) = body else {
        return push_statement(items, Some(name), start, stmt);
    };
    push_class_nested(
        items,
        &name,
        start,
        stmt.end_byte(),
        &body,
        src,
        test_key,
        |n| nested_suite(n, src),
    );
}

/// The units both sides add that must conflict if git's line merge does: rival
/// test cases ([`rival_adds`]) and one member in two spellings
/// ([`escaped_adds::rivals`]).
fn rival_units(versions: &[&[Entity]]) -> Option<[Vec<String>; 2]> {
    let [mut ours, mut theirs] = rival_adds(versions)?;
    if let [base, o, t] = versions {
        let [more_ours, more_theirs] = escaped_adds::rivals(base, o, t);
        ours.extend(more_ours);
        theirs.extend(more_theirs);
    }
    Some([ours, theirs])
}

/// The entities each side adds where both sides add test cases at one
/// place in one suite whose names share a word that the suite's path and
/// its base cases don't use (bead yonk-qj2l): express dde1f7d6e8d8
/// `test/res.clearCookie.js`, where one side adds "should set expires
/// when passed" and the other "should ignore user supplied expires
/// param". Such cases likely pin rival behaviour of the code under test,
/// so keeping both would be a false clean merge; git conflicts there.
///
/// Returns (ours' names, theirs' names): per side, every named entity it
/// adds after the base entity the rival cases follow, up to the next base
/// entity (the rival cases and their neighbours added at that place). The
/// merge conflicts just those (bead yonk-ysd4) and merges the rest of the
/// file as usual. Both empty when there are no rivals; `None` when the
/// run includes something outside the suite, so the line merge decides.
/// Include split suites and their descendants. The merge pins their
/// closer units alongside those names.
/// `versions` are (base, ours, theirs).
fn rival_adds(versions: &[&[Entity]]) -> Option<[Vec<String>; 2]> {
    let [base, ours, theirs] = versions else {
        return Some([Vec::new(), Vec::new()]);
    };
    let in_base: HashSet<&str> = base.iter().map(|e| e.name.as_str()).collect();
    // Per side: (suite, the base entity the case follows) -> its name words.
    type Adds<'a> = HashMap<(&'a str, &'a str), Vec<String>>;
    fn adds<'a>(side: &'a [Entity], in_base: &HashSet<&str>) -> Adds<'a> {
        let mut out = Adds::new();
        let mut anchor = "";
        for e in side {
            if in_base.contains(e.name.as_str()) {
                anchor = &e.name;
                continue;
            }
            if let Some((suite, title)) = test_case_title(e) {
                out.entry((suite, anchor)).or_default().extend(title_words(&title));
            }
        }
        out
    }
    let (o, t) = (adds(ours, &in_base), adds(theirs, &in_base));
    // The places with rivals: anchor -> suite.
    let mut places: HashMap<&str, &str> = HashMap::new();
    for (&(suite, anchor), words) in &o {
        let Some(theirs) = t.get(&(suite, anchor)) else {
            continue;
        };
        // Words the suite already uses ("send" in `.send(body)` or in
        // "should send a string") say nothing about a rivalry.
        let mut known = title_words(&super::unescape_key(suite));
        for e in base.iter() {
            if let Some((_, title)) = test_case_title(e).filter(|(s, _)| *s == suite) {
                known.extend(title_words(&title));
            }
        }
        if words.iter().any(|w| !known.contains(w) && theirs.contains(w))
            && *places.entry(anchor).or_insert(suite) != suite
        {
            return None;
        }
    }
    if places.is_empty() {
        return Some([Vec::new(), Vec::new()]);
    }
    // A split suite's children follow their parent in the same run.
    // Dots in test titles are escaped by test_key.
    let run = |side: &[Entity]| -> Option<Vec<String>> {
        let mut anchor = "";
        let mut out: Vec<String> = Vec::new();
        let mut start = 0;
        for e in side {
            if in_base.contains(e.name.as_str()) {
                anchor = &e.name;
                start = out.len();
                continue;
            }
            let Some(&suite) = places.get(anchor) else {
                continue;
            };
            if e.kind == EntityKind::Interstitial {
                continue;
            }
            let member = e.kind == EntityKind::Method
                && split_member(&e.name).is_some_and(|(parent, _)| {
                    parent == suite || out[start..].iter().any(|n| n == parent)
                });
            if !member {
                return None;
            }
            out.push(e.name.clone());
        }
        Some(out)
    };
    Some([run(ours)?, run(theirs)?])
}

/// A split test case or nested suite entity's (suite key, unescaped
/// title): `describe('res').it('should send')` is (`describe('res')`,
/// `should send`). `None` for any other entity.
fn test_case_title(e: &Entity) -> Option<(&str, String)> {
    if e.kind != EntityKind::Method {
        return None;
    }
    let (suite, member) = e.name.rsplit_once('.')?;
    let (callee, rest) = member.split_once("('")?;
    let callee = callee.split_once("%2E").map_or(callee, |(c, _)| c);
    if !(SUITES.contains(&callee) || CASES.contains(&callee)) {
        return None;
    }
    Some((suite, super::unescape_key(rest.strip_suffix("')")?)))
}

/// The words of a test title that can name what it tests: lowercased
/// alphanumeric runs of three or more characters, minus filler.
fn title_words(title: &str) -> Vec<String> {
    const FILLER: &[&str] = &[
        "should", "the", "and", "when", "with", "for", "not", "from", "that", "this", "are",
        "has", "have", "can", "does", "its", "into", "describe", "context", "suite", "it",
        "test", "specify", "only", "skip",
    ];
    title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 3)
        .map(str::to_lowercase)
        .filter(|w| !FILLER.contains(&w.as_str()))
        .collect()
}

/// Collapse each split suite ([`push_suite`]) whose name another top-level
/// item shares back into one [`EntityKind::Statement`]: repeated statements
/// stay in the gaps, and so pairing them by position is never a guess.
/// `suites` are the suites' item ranges, in order.
fn unsplit_repeated_suites(items: &mut Vec<Item>, suites: &[std::ops::Range<usize>]) {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for i in items
        .iter()
        .filter(|i| matches!(i.kind, EntityKind::Class | EntityKind::Statement))
    {
        *counts.entry(i.name.as_str()).or_insert(0) += 1;
    }
    let repeated: Vec<bool> = suites
        .iter()
        .map(|r| counts.get(items[r.start].name.as_str()).is_some_and(|&n| n > 1))
        .collect();
    if !repeated.contains(&true) {
        return;
    }
    let old = std::mem::take(items);
    let mut next = 0;
    for (r, rep) in suites.iter().zip(repeated) {
        items.extend(old[next..r.start].iter().cloned());
        let header = &old[r.start];
        if rep {
            items.push(Item {
                kind: EntityKind::Statement,
                name: header.name.clone(),
                start: header.start,
                end: header.end.max(old[r.clone()].iter().map(|i| i.end).max().unwrap_or(0)),
            });
        } else {
            items.extend(old[r.clone()].iter().cloned());
        }
        next = r.end;
    }
    items.extend(old[next..].iter().cloned());
}

#[cfg(test)]
#[path = "ecma_iife_tests.rs"]
mod iife_tests;

#[cfg(test)]
mod tests {
    use super::super::conformance::{assert_conflicts, assert_entity_merge, named};
    use crate::line::{merge_lines, Labels};
    use crate::merge::{merge_files_report, MergeOptions, MergeOutcome};
    use super::super::parse_entities;
    use crate::{EntityKind, Language};
    use std::path::Path;
    use EntityKind::{Class, Function, Method, Statement, Type};

    const TS: Language = Language::TypeScript;

    fn names(src: &str) -> Vec<(EntityKind, String)> {
        named(TS, src)
    }

    fn keys(want: &[(EntityKind, &str)]) -> Vec<(EntityKind, String)> {
        want.iter().map(|(k, n)| (*k, n.to_string())).collect()
    }

    #[test]
    fn interface_members_are_entities() {
        let src = "\
export interface Api<T> extends Base {
  // The id.
  id: string;
  name?: string,
  readonly 'quoted': number;
  fetch(id: string): T;
  fetch(id: number): T;
  get size(): number;
  (input: string): T;
  new (input: string): Api<T>;
  [key: string]: unknown;
  [index: number]: T;
}

function f() {}
";
        assert_eq!(
            names(src),
            keys(&[
                (Class, "Api"),
                (Method, "Api.id"),
                (Method, "Api.name"),
                (Method, "Api.quoted"),
                (Method, "Api.fetch"),
                (Method, "Api.fetch#2"),
                (Method, "Api.get size"),
                (Method, "Api.()"),
                (Method, "Api.new()"),
                (Method, "Api.[string]"),
                (Method, "Api.[number]"),
                (Function, "f"),
            ])
        );
        // A member owns its leading comment and its `,` separator.
        let e = parse_entities(TS, src).unwrap();
        let text = |name: &str| {
            let e = e.iter().find(|e| e.name == name).unwrap();
            &src[e.span.clone()]
        };
        assert_eq!(text("Api.id"), "  // The id.\n  id: string;\n");
        assert_eq!(text("Api.name"), "  name?: string,\n");
    }

    #[test]
    fn one_name_has_one_key() {
        // What each name is in a class and in an interface.
        for (written, class, interface) in [
            ("k", "k", "k"),
            ("'k'", "k", "k"),
            ("\"k\"", "k", "k"),
            ("['k']", "k", "k"),
            ("[1]", "1", "1"),
            ("0x1", "1", "1"),
            ("'01'", "01", "01"),
            ("\"a-b\"", "'a-b'", "'a-b'"),
            ("''", "''", "''"),
            ("'()'", "'()'", "'()'"),
            ("'get k'", "'get k'", "'get k'"),
            ("'#k'", "'#k'", ""),
            // Not surely known, or with an escape: as written.
            (r"'\x6b'", r"'\x6b'", r"'\x6b'"),
            (r"\u006b", r"\u006b", r"\u006b"),
            ("[k]", "[k]", "[k]"),
            (r"'a\nb'", r"'a\nb'", r"'a\nb'"),
            // Only the first two are the constructor of a class.
            ("constructor", "constructor", "constructor"),
            ("'constructor'", "constructor", "constructor"),
            ("['constructor']", "['constructor']", "constructor"),
            ("[ 'constructor' ]", "['constructor']", "constructor"),
            ("[\"constructor\"]", "['constructor']", "constructor"),
            ("[`constructor`]", "['constructor']", "constructor"),
            // In brackets, spacing, quotes, comments, parentheses, type
            // assertions and escapes don't count.
            ("[ 'k' ]", "k", "k"),
            ("[`k`]", "k", "k"),
            ("[('k' as const)]", "k", "k"),
            ("['k' /* \\ */]", "k", "k"),
            (r"['\x6b']", "k", "k"),
            ("[ 0x1 ]", "1", "1"),
            ("[ \"a-b\" ]", "'a-b'", "'a-b'"),
            ("[ k ]", "[k]", "[k]"),
            ("[(k)]", "[k]", "[k]"),
            ("[k!]", "[k]", "[k]"),
            ("[k /* c */]", "[k]", "[k]"),
            // Not the key of `'a\b'`, which holds no backslash.
            (r"['a\\b']", r"['a\\b']", r"['a\\b']"),
            (r"[`a\nb`]", r"['a\u{a}b']", r"['a\u{a}b']"),
        ] {
            let key = |src: String, prefix: &str| {
                let found = parse_entities(TS, &src).unwrap();
                let mut keys = found.iter().filter_map(|e| e.name.strip_prefix(prefix));
                keys.next().unwrap_or_default().to_string()
            };
            let of = |body: &str| key(format!("class C {{\n  {body}\n}}\n"), "C.");
            assert_eq!(of(&format!("{written}() {{}}")), class, "{written}");
            let of = |body: &str| key(format!("interface I {{\n  {body}\n}}\n"), "I.");
            assert_eq!(of(&format!("{written}(): 1;")), interface, "{written}");
            assert_eq!(of(&format!("{written}: 1;")), interface, "{written}");
        }
    }

    #[test]
    fn object_type_aliases_and_explicit_enums_are_split() {
        let src = "\
type Dto = {
  id: string;
  [K: string]: unknown;
};

declare enum E {
  A = 1,
  'b-c' = A << 1,
  D = \"d\"
}
";
        assert_eq!(
            names(src),
            keys(&[
                (Class, "Dto"),
                (Method, "Dto.id"),
                (Method, "Dto.[string]"),
                (Class, "E"),
                (Method, "E.A"),
                (Method, "E.'b-c'"),
                (Method, "E.D"),
            ])
        );
    }

    #[test]
    fn unsafe_bodies_stay_whole() {
        for (src, name) in [
            // One line, or members sharing a line.
            ("interface A { x: string }\n", "A"),
            ("interface A {\n  x: string; y: number;\n}\n", "A"),
            ("type A = {\n  x: string;\n} & B;\n", "A"),
            ("type A = { x: string };\n", "A"),
            // No members.
            ("interface A {\n}\n", "A"),
            ("interface A {\n  // nothing yet\n}\n", "A"),
            // Names holding a key separator.
            ("interface A {\n  'a.b': string;\n}\n", "A"),
            ("interface A {\n  [a?.b]: string;\n}\n", "A"),
            // Implicit enum values, even one.
            ("enum A {\n  X,\n  Y,\n}\n", "A"),
            ("enum A {\n  X = 1,\n  Y,\n}\n", "A"),
            ("const enum A {\n  X = 'x',\n  Y\n}\n", "A"),
        ] {
            assert_eq!(names(src), keys(&[(Type, name)]), "{src}");
        }
    }

    const BASE: &str = "\
export interface Props {
  id: string;
  label: string;
}

export function render(p: Props) {
  return p.label;
}
";

    #[test]
    fn both_sides_add_members() {
        let at_end = |extra: &str| BASE.replace("  label: string;\n", &format!("  label: string;\n{extra}"));
        let ours = at_end("  size: number;\n");
        let theirs = at_end("  color: string;\n");
        assert!(!merge_lines(BASE, &ours, &theirs, &Labels::default()).is_clean());
        assert_entity_merge(
            "a.ts",
            BASE,
            &ours,
            &theirs,
            &at_end("  size: number;\n  color: string;\n"),
        );
        // At the top.
        let at_top = |extra: &str| BASE.replace("  id: string;\n", &format!("{extra}  id: string;\n"));
        assert_entity_merge(
            "a.ts",
            BASE,
            &at_top("  a: number;\n"),
            &at_top("  b: number;\n"),
            &at_top("  a: number;\n  b: number;\n"),
        );
        // The same member added identically is kept once.
        let r = merge_files_report(
            Path::new("a.ts"),
            BASE,
            &ours,
            &ours,
            &MergeOptions::default(),
        )
        .unwrap();
        assert_eq!(r.outcome, MergeOutcome::Clean(ours.clone()));
        // The same member added differently conflicts.
        assert_conflicts("a.ts", BASE, &ours, &at_end("  size: string;\n"));
    }

    #[test]
    fn member_edits() {
        let id = BASE.replace("id: string;", "id: number;");
        let label = BASE.replace("label: string;", "label?: string;");
        let both = id.replace("label: string;", "label?: string;");
        assert_entity_merge("a.ts", BASE, &id, &label, &both);
        // Both sides edit one member.
        assert_conflicts("a.ts", BASE, &id, &BASE.replace("id: string;", "id: bigint;"));
        // A member deleted against an edit of it.
        assert_conflicts("a.ts", BASE, &id, &BASE.replace("  id: string;\n", ""));
    }

    #[test]
    fn enum_members() {
        let base = "export enum S {\n  A = 1,\n  B = 2,\n}\n";
        let add = |m: &str| base.replace("  B = 2,\n", &format!("  B = 2,\n{m}"));
        assert_entity_merge(
            "a.ts",
            base,
            &add("  C = 3,\n"),
            &add("  D = 4,\n"),
            &add("  C = 3,\n  D = 4,\n"),
        );
        // One side adds a member without a value: the enum is whole there,
        // split in the others, and the values may shift.
        assert_conflicts("a.ts", base, &add("  C,\n"), &add("  D = 4,\n"));
        assert_conflicts("a.ts", base, &add("  D = 4,\n"), &add("  C,\n"));
        // Implicit values throughout: both adds conflict.
        let base = "export enum S {\n  A,\n  B,\n}\n";
        let add = |m: &str| base.replace("  B,\n", &format!("  B,\n{m}"));
        assert_conflicts("a.ts", base, &add("  C,\n"), &add("  D,\n"));
        // No trailing comma: concatenating the adds would drop one, so the
        // merge must not come out clean with broken syntax.
        let base = "enum S {\n  A = 1,\n  B = 2\n}\n";
        let ours = "enum S {\n  A = 1,\n  B = 2,\n  C = 3\n}\n";
        let theirs = "enum S {\n  A = 1,\n  B = 2,\n  D = 4\n}\n";
        let r = merge_files_report(
            Path::new("a.ts"),
            base,
            ours,
            theirs,
            &MergeOptions::default(),
        )
        .unwrap();
        if let MergeOutcome::Clean(text) = &r.outcome {
            assert!(parse_entities(TS, text).is_ok(), "broken clean merge: {text}");
        }
    }

    /// Structural changes on one side against a member added on the other:
    /// each merge conflicts or gives exactly the right answer, never a
    /// different clean result.
    #[test]
    fn structural_changes_never_merge_wrong() {
        let add = BASE.replace("  label: string;\n", "  label: string;\n  size: number;\n");
        let with_add = |f: &dyn Fn(&str) -> String| Some(f(&add));
        let to_alias = |s: &str| {
            s.replace("export interface Props {", "export type Props = {")
                .replace("}\n\nexport", "};\n\nexport")
        };
        let renamed = |s: &str| {
            s.replace("interface Props", "interface ButtonProps")
                .replace("p: Props", "p: ButtonProps")
        };
        let delete = BASE.replace(
            "export interface Props {\n  id: string;\n  label: string;\n}\n\n",
            "",
        );
        let one_line = BASE.replace(
            "{\n  id: string;\n  label: string;\n}",
            "{ id: string; label: string }",
        );
        let reorder = BASE.replace(
            "  id: string;\n  label: string;\n",
            "  label: string;\n  id: string;\n",
        );
        let cases: Vec<(&str, String, Option<String>)> = vec![
            ("delete", delete, None),
            ("one line", one_line, None),
            ("rename", renamed(BASE), with_add(&renamed)),
            ("to type alias", to_alias(BASE), with_add(&to_alias)),
            ("to class", BASE.replace("interface Props", "class Props"), None),
            // Member order carries no meaning in an interface.
            (
                "reorder",
                reorder,
                Some(BASE.replace(
                    "  id: string;\n  label: string;\n",
                    "  label: string;\n  size: number;\n  id: string;\n",
                )),
            ),
        ];
        for (what, ours, right) in cases {
            for (o, t) in [(&ours, &add), (&add, &ours)] {
                let r = merge_files_report(Path::new("a.ts"), BASE, o, t, &MergeOptions::default())
                    .unwrap();
                let MergeOutcome::Clean(text) = &r.outcome else {
                    continue;
                };
                let git = merge_lines(BASE, o, t, &Labels::default());
                let ok = right.as_ref() == Some(text) || (git.is_clean() && git.text == *text);
                assert!(ok, "{what}: wrong clean merge {r:?}");
            }
        }
    }

    #[test]
    fn kind_changes_are_caught() {
        let split = "enum S {\n  A = 1,\n}\n";
        let whole = "enum S {\n  A,\n}\n";
        let [a, b] = [split, whole].map(|s| parse_entities(TS, s).unwrap());
        assert!(super::kind_changed(&[&a, &b]));
        assert!(!super::kind_changed(&[&a, &a, &a]));
        // A class and a namespace sharing a name in every version is fine.
        let both = parse_entities(TS, "class C {\n  x = 1;\n}\nnamespace C {}\n").unwrap();
        assert!(!super::kind_changed(&[&both, &both]));
    }

    #[test]
    fn containers_are_labelled_by_their_keyword() {
        let src = "\
// A shape.
export interface Shape {
  w: number;
  h: number;
}
interface Tag { id: string }
/** Colours. */
export const enum Color {
  Red = 1,
  Blue = 2,
}
enum Dir {
  Up,
}
export type Point = {
  x: number;
  y: number;
};
type Id = string;
@sealed
export default abstract class Base {
  run() {}
}
class Plain {
  x = 1;
}
declare namespace NS {}
";
        let entities = parse_entities(TS, src).unwrap();
        let label = |name: &str| {
            let e = entities
                .iter()
                .find(|e| e.name == name && e.kind != EntityKind::Interstitial)
                .unwrap_or_else(|| panic!("no entity {name}"));
            let kind = e.kind;
            (kind, TS.container_label(kind, &src[e.span.clone()]))
        };
        let cases: &[(&str, EntityKind, Option<&str>)] = &[
            // Split into members: a `Class` header, labelled by keyword.
            ("Shape", Class, Some("interface")),
            ("Color", Class, Some("enum")),
            ("Point", Class, Some("type")),
            // Kept whole: a `Type`, labelled the same way.
            ("Tag", Type, Some("interface")),
            ("Dir", Type, Some("enum")),
            ("Id", Type, None),
            ("NS", Type, None),
            // Real classes keep `class`.
            ("Base", Class, None),
            ("Plain", Class, None),
            // Members and other kinds are never relabelled.
            ("Shape.w", Method, None),
            ("Color.Red", Method, None),
        ];
        for &(name, kind, want) in cases {
            assert_eq!(label(name), (kind, want), "{name}");
        }
        // The JavaScript and TSX packs share the labels.
        for lang in [Language::Tsx, Language::JavaScript] {
            assert_eq!(
                lang.container_label(Class, "/* c */ export enum E {"),
                Some("enum")
            );
        }
        // An unterminated comment or no keyword at all: no label.
        assert_eq!(TS.container_label(Class, "/* open"), None);
        assert_eq!(TS.container_label(Type, ""), None);
        assert_eq!(TS.container_label(Function, "interface X {}"), None);
    }

    const JS: Language = Language::JavaScript;

    const SUITE: &str = "\
'use strict';

describe('res', function(){
  before(function(){
    setup();
  })

  describe('.send(body)', function(){
    it('should send a string', function(done){
      send('a');
      done();
    })

    it.only('should set length', () => {
      len();
    });
  })

  it('should exist', function(){
    ok(res);
  })
})
";

    #[test]
    fn test_suites_split_into_cases() {
        let want = [
            (Class, "describe('res')"),
            (Method, "describe('res').describe('%2Esend(body)')"),
            (Method, "describe('res').describe('%2Esend(body)').it('should send a string')"),
            (Method, "describe('res').describe('%2Esend(body)').it%2Eonly('should set length')"),
            (Method, "describe('res').it('should exist')"),
        ];
        for lang in [JS, TS] {
            assert_eq!(named(lang, SUITE), keys(&want), "{lang:?}");
        }
        // Hooks stay in the gaps, with the header.
        let e = parse_entities(JS, SUITE).unwrap();
        let header = e.iter().find(|e| e.name == "describe('res')").unwrap();
        assert!(SUITE[header.span.clone()].contains("setup();"));
    }

    #[test]
    fn unsafe_suites_stay_whole() {
        for src in [
            // No cases.
            "describe('a', function(){\n  before(x);\n})\n",
            "describe('a', function(){})\n",
            // A case on one line with another statement.
            "describe('a', function(){\n  it('x', f); it('y', g);\n})\n",
            // The same case twice, at any depth.
            "describe('a', function(){\n  it('x', f);\n  it('x', g);\n})\n",
            "describe('a', function(){\n  describe('b', function(){\n    it('x', f);\n    it('x', g);\n  })\n})\n",
            // Not a plain string.
            "describe(name, function(){\n  it('x', f);\n})\n",
        ] {
            let got = named(JS, src);
            assert!(
                got.iter().all(|(k, _)| *k != Class && *k != Method),
                "{src}: {got:?}"
            );
        }
        // A top-level suite repeated is one statement each, and repeated
        // statements stay in the gaps.
        let src = "describe('a', function(){\n  it('x', f);\n})\n\ndescribe('a', function(){\n  it('y', f);\n})\n";
        assert_eq!(named(JS, src), keys(&[]));
    }

    /// `SUITE` with `case` added after the nested suite's last case.
    fn with_case(case: &str) -> String {
        SUITE.replace("      len();\n    });\n", &format!("      len();\n    }});\n{case}"))
    }

    fn between_cases(add: &str) -> String {
        SUITE.replace(
            "      done();\n    })\n",
            &format!("      done();\n    }})\n{add}"),
        )
    }

    #[test]
    fn both_sides_add_cases_to_one_suite() {
        let a = "\n    it('should send a buffer', function(){\n      buf();\n    })\n";
        let b = "\n    it('should send null', function(){\n      nul();\n    })\n";
        let ours = with_case(a);
        let theirs = with_case(b);
        assert!(!merge_lines(SUITE, &ours, &theirs, &Labels::default()).is_clean());
        assert_entity_merge("t.js", SUITE, &ours, &theirs, &with_case(&format!("{a}{b}")));
        // Cases added to different suites, and a top-level case.
        let top = SUITE.replace(
            "    ok(res);\n  })\n",
            "    ok(res);\n  })\n\n  it('should be fast', function(){\n    fast();\n  })\n",
        );
        let both = with_case(a).replace(
            "    ok(res);\n  })\n",
            "    ok(res);\n  })\n\n  it('should be fast', function(){\n    fast();\n  })\n",
        );
        assert_entity_merge("t.js", SUITE, &ours, &top, &both);
    }

    /// Bead yonk-qj2l: cases both sides add at one place in one suite,
    /// whose titles share a word new to the suite, likely pin rival
    /// behaviour (express dde1f7d6e8d8 `test/res.clearCookie.js`), so the
    /// line merge decides and conflicts as git does. Other adds still merge.
    #[test]
    fn rival_cases_added_at_one_place_conflict() {
        let case = |callee: &str, title: &str| {
            format!("\n    {callee}('{title}', function(){{\n      x();\n    }})\n")
        };
        let at_top = |c: &str| {
            SUITE.replace(
                "    ok(res);\n  })\n",
                &format!("    ok(res);\n  }})\n{}", c.replace("\n    ", "\n  ")),
            )
        };
        // (ours, theirs, conflicts)
        let rows: &[(String, String, bool)] = &[
            // A shared word new to the suite: rivals.
            (
                with_case(&case("it", "should set maxAge when passed")),
                with_case(&case("it", "should ignore maxAge")),
                true,
            ),
            (
                with_case(&case("it.only", "should cache the ETag")),
                with_case(&case("it", "should skip etag")),
                true,
            ),
            // Nested suites count too.
            (
                with_case(&case("describe", "with a Buffer")),
                with_case(&case("it", "should reject a buffer")),
                true,
            ),
            // Words the suite already uses don't count.
            (
                with_case(&case("it", "should send a string twice")),
                with_case(&case("it", "should send a string once")),
                false,
            ),
            (
                with_case(&case("it", "should set length of a buffer")),
                with_case(&case("it", "should set length of null")),
                false,
            ),
            // The same word in cases added in different suites.
            (
                with_case(&case("it", "should set maxAge")),
                at_top(&case("it", "should ignore maxAge")),
                false,
            ),
        ];
        for (ours, theirs, conflicts) in rows {
            for (o, t) in [(ours, theirs), (theirs, ours)] {
                let r = merge_files_report(Path::new("t.js"), SUITE, o, t, &MergeOptions::default())
                    .unwrap();
                if *conflicts {
                    assert!(!merge_lines(SUITE, o, t, &Labels::default()).is_clean());
                    assert_conflicts("t.js", SUITE, o, t);
                    // Only the rival cases conflict (bead yonk-ysd4): each
                    // side's resolution gives back that side's file.
                    assert_eq!(r.strategy, crate::merge::MergeStrategy::Entity);
                    let text = r.outcome.text();
                    assert_eq!(&take_side(text, true), o, "{text}");
                    assert_eq!(&take_side(text, false), t, "{text}");
                } else {
                    assert!(
                        matches!(r.outcome, MergeOutcome::Clean(_)),
                        "{o}\n---\n{t}\n---\n{}",
                        r.outcome.text()
                    );
                }
            }
        }
    }

    /// Resolve every conflict block of `text` to ours (`ours`) or theirs.
    fn take_side(text: &str, ours: bool) -> String {
        // 0 outside a block, 1 in ours, 2 in the base, 3 in theirs.
        let mut at = 0;
        let mut out = String::new();
        for line in text.split_inclusive('\n') {
            let marker = |c: &str| line.starts_with(&c.repeat(7));
            match at {
                0 if marker("<") => at = 1,
                1 | 2 if marker("|") => at = 2,
                1 | 2 if marker("=") => at = 3,
                3 if marker(">") => at = 0,
                0 => out.push_str(line),
                1 if ours => out.push_str(line),
                3 if !ours => out.push_str(line),
                _ => {}
            }
        }
        out
    }

    /// Bead yonk-ysd4: rival cases conflict on their own, in one block
    /// where git has one, and the rest of the file merges entity by entity
    /// as it would without them, even where git's line merge conflicts.
    #[test]
    fn rival_cases_conflict_alone_and_the_rest_merges() {
        let case = |title: &str| {
            format!("\n    it('{title}', function(){{\n      x();\n    }})\n")
        };
        let (a1, a2) = (case("should set expires"), case("should set maxAge and expires"));
        let (b1, b2) = (case("should ignore maxAge"), case("should ignore expires"));
        // Both sides also add a function at the top of the file and edit
        // different cases: git conflicts at the top, the entity merge not.
        let top = |f: &str, s: String| s.replacen("'use strict';\n", &format!("'use strict';\n{f}"), 1);
        let fa = "\nfunction fa() {\n  return 1;\n}\n";
        let fb = "\nfunction fb() {\n  return 2;\n}\n";
        let edit_o = |s: String| top(fa, s.replace("send('a');", "send('o');"));
        let edit_t = |s: String| top(fb, s.replace("ok(res);", "ok(res, 't');"));
        let ours = edit_o(with_case(&format!("{a1}{a2}")));
        let theirs = edit_t(with_case(&format!("{b1}{b2}")));
        assert!(!merge_lines(SUITE, &ours, &theirs, &Labels::default()).is_clean());
        let both = |file: String, first: &str, second: &str| {
            let s = file
                .replace("send('a');", "send('o');")
                .replace("ok(res);", "ok(res, 't');");
            top(&format!("{first}{second}"), s)
        };
        for (o, t, mine, other, f1, f2) in [
            (&ours, &theirs, format!("{a1}{a2}"), format!("{b1}{b2}"), fa, fb),
            (&theirs, &ours, format!("{b1}{b2}"), format!("{a1}{a2}"), fb, fa),
        ] {
            let r = merge_files_report(Path::new("t.js"), SUITE, o, t, &MergeOptions::default())
                .unwrap();
            assert_eq!(r.strategy, crate::merge::MergeStrategy::Entity);
            let text = r.outcome.text();
            // One block, between the rival cases' differing lines.
            assert_eq!(r.outcome.conflicts(), 1, "{text}");
            // Taking one side keeps its cases and every other change of
            // both sides, merged as the entity merge does without rivals.
            assert_eq!(take_side(text, true), both(with_case(&mine), f1, f2), "{text}");
            assert_eq!(take_side(text, false), both(with_case(&other), f1, f2), "{text}");
            // diff3 shows an empty base for the block; same resolutions.
            let mut opts = MergeOptions::default();
            opts.line.style = crate::line::ConflictStyle::Diff3;
            let r = merge_files_report(Path::new("t.js"), SUITE, o, t, &opts).unwrap();
            let text = r.outcome.text();
            assert!(text.contains("|||||||"), "{text}");
            assert_eq!(take_side(text, true), both(with_case(&mine), f1, f2), "{text}");
            assert_eq!(take_side(text, false), both(with_case(&other), f1, f2), "{text}");
        }
        let nested = "\n    describe('with a Buffer', function(){\n      it('should send it', function(){\n        x();\n      })\n    })\n";
        let reject = case("should reject a buffer");
        let rival = nested
            .replace("with a Buffer", "without a buffer")
            .replace("send it", "reject it");
        // A following sibling gives the inner suite its own closer.
        let deep = nested.replace(
            "      it(",
            "      describe('inner', function(){\n        it('works', f);\n      })\n      it(",
        );
        for (a, b) in [
            (nested, reject.as_str()),
            (nested, rival.as_str()),
            (deep.as_str(), reject.as_str()),
        ] {
            let (left, right) = (between_cases(a), between_cases(b));
            let (edited_left, edited_right) = (edit_o(left.clone()), edit_t(right.clone()));
            for (o, t, edited_o, edited_t, f1, f2) in [
                (&left, &right, &edited_left, &edited_right, fa, fb),
                (&right, &left, &edited_right, &edited_left, fb, fa),
            ] {
                let check = |o: &str, t: &str, mine: &str, other: &str| {
                    let r = merge_files_report(
                        Path::new("t.js"),
                        SUITE,
                        o,
                        t,
                        &MergeOptions::default(),
                    )
                    .unwrap();
                    let text = r.outcome.text();
                    assert_eq!(r.strategy, crate::merge::MergeStrategy::Entity, "{text}");
                    assert_eq!(r.outcome.conflicts(), 1, "{text}");
                    assert_eq!(take_side(text, true), mine, "{text}");
                    assert_eq!(take_side(text, false), other, "{text}");
                };
                check(o, t, o, t);
                check(edited_o, edited_t, &both(o.clone(), f1, f2), &both(t.clone(), f1, f2));
            }
        }
        // Added last, its closer unit also closes the enclosing suite.
        let (o, t) = (with_case(nested), with_case(&reject));
        for (o, t) in [(&o, &t), (&t, &o)] {
            let r = merge_files_report(Path::new("t.js"), SUITE, o, t, &MergeOptions::default())
                .unwrap();
            let text = r.outcome.text();
            assert!(r.outcome.conflicts() > 0, "{text}");
            assert_eq!(
                r.strategy,
                crate::merge::MergeStrategy::Line(crate::merge::FallbackReason::Ambiguous)
            );
            assert_eq!(&take_side(text, true), o, "{text}");
            assert_eq!(&take_side(text, false), t, "{text}");
        }
    }

    #[test]
    fn edits_to_cases() {
        let ours = SUITE.replace("send('a');", "send('b');");
        let theirs = SUITE.replace("ok(res);", "ok(res, 1);");
        let both = ours.replace("ok(res);", "ok(res, 1);");
        assert_entity_merge("t.js", SUITE, &ours, &theirs, &both);
        // Both edit one case.
        assert_conflicts("t.js", SUITE, &ours, &SUITE.replace("send('a');", "send('c');"));
        // One deletes the case the other edits.
        let deleted = SUITE.replace(
            "  it('should exist', function(){\n    ok(res);\n  })\n",
            "",
        );
        assert_conflicts("t.js", SUITE, &deleted, &theirs);
    }

    #[test]
    fn duplicate_cases_fall_back_to_lines() {
        // Two `it('x')` in one suite: the suite is one statement, and both
        // sides adding cases after them conflicts as in git.
        let base = "describe('a', function(){\n  it('x', function(){\n    one();\n  })\n\n  it('x', function(){\n    two();\n  })\n})\n";
        let add = |c: &str| base.replace("    two();\n  })\n", &format!("    two();\n  }})\n{c}"));
        let ours = add("\n  it('y', function(){\n    y();\n  })\n");
        let theirs = add("\n  it('z', function(){\n    z();\n  })\n");
        assert!(!merge_lines(base, &ours, &theirs, &Labels::default()).is_clean());
        assert_conflicts("t.js", base, &ours, &theirs);
        // One side adds a duplicate case, the other another case: the suite
        // splits in two versions and is one statement in the third, so the
        // line merge decides. Git conflicts, and so does the merge.
        let base = "describe('a', function(){\n  it('x', function(){\n    one();\n  })\n})\n";
        let add = |c: &str| base.replace("    one();\n  })\n", &format!("    one();\n  }})\n{c}"));
        let ours = add("\n  it('x', function(){\n    two();\n  })\n");
        let theirs = add("\n  it('z', function(){\n    z();\n  })\n");
        assert!(!merge_lines(base, &ours, &theirs, &Labels::default()).is_clean());
        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
            assert_conflicts("t.js", base, o, t);
            let r = merge_files_report(Path::new("t.js"), base, o, t, &MergeOptions::default())
                .unwrap();
            assert_eq!(
                r.strategy,
                crate::merge::MergeStrategy::Line(crate::merge::FallbackReason::Ambiguous)
            );
        }
    }

    #[test]
    fn renamed_suite_merges_with_an_added_one() {
        let base = "describe('app.route', function(){\n  it('t', function(){\n    x();\n  })\n})\n";
        let ours = base.replace("app.route", "app.mountpath");
        let extra = "\ndescribe('env', function(){\n  it('u', function(){\n    y();\n  })\n})\n";
        let theirs = format!("{base}{extra}");
        assert_entity_merge("t.js", base, &ours, &theirs, &format!("{ours}{extra}"));
    }

    /// Interface and object type members read as `field` or `method`, enum
    /// members as `member`; class members keep their kind's label.
    #[test]
    fn member_labels() {
        let cases: &[(&str, &str, Option<&str>)] = &[
            ("enum", "Red = 1,", Some("member")),
            ("enum", "  /** c */\n  'a-b' = 'x',", Some("member")),
            ("interface", "  w: number;", Some("field")),
            ("interface", "  /** doc (x) */\n  w?: number;", Some("field")),
            ("interface", "readonly id: string", Some("field")),
            ("interface", "readonly: boolean;", Some("field")),
            ("interface", "readonly?(): void;", Some("method")),
            ("interface", "'a-b': string,", Some("field")),
            ("interface", "\"q\\\"(\": string;", Some("field")),
            ("interface", "0: string;", Some("field")),
            ("interface", "[key: string]: number;", Some("field")),
            ("interface", "[Symbol.iterator](): Iterator<T>;", Some("method")),
            ("interface", "f: () => void;", Some("field")),
            ("interface", "f(): void;", Some("method")),
            ("interface", "f?<T>(x: T): T;", Some("method")),
            ("interface", "(x: number): string;", Some("method")),
            ("interface", "<T>(x: T): T;", Some("method")),
            ("interface", "new (x: number): Shape;", Some("method")),
            ("interface", "new: number;", Some("field")),
            ("interface", "get size(): number;", Some("method")),
            ("interface", "get: number;", Some("field")),
            ("interface", "set(v: number): void;", Some("method")),
            ("type", "  x: number;", Some("field")),
            ("type", "  m(): void;", Some("method")),
            // Text that reads as neither: a neutral `member`.
            ("interface", "/* open", Some("member")),
            ("interface", "", Some("member")),
            ("interface", "'open", Some("member")),
            ("interface", "x = 1", Some("member")),
            // Class members and other containers keep their label.
            ("class", "x = 1;", None),
            ("class", "m() {}", None),
            ("fn", "x", None),
        ];
        for &(container, text, want) in cases {
            for lang in [TS, Language::Tsx, Language::JavaScript] {
                assert_eq!(lang.member_label(container, text), want, "{container}: {text:?}");
            }
        }
        assert_eq!(Language::Python.member_label("interface", "x: int"), None);
    }

    /// Split test suites read as `suite`, their members as `suite` or
    /// `case`; a whole suite statement and a class keep their labels.
    #[test]
    fn suite_and_case_labels() {
        for lang in [JS, TS, Language::Tsx] {
            let e = parse_entities(lang, SUITE).unwrap();
            let header = e.iter().find(|e| e.name == "describe('res')").unwrap();
            let text = &SUITE[header.span.clone()];
            assert_eq!(lang.container_label(Class, text), Some("suite"), "{lang:?}");
            let members: Vec<_> = e
                .iter()
                .filter(|e| e.kind == Method)
                .map(|m| lang.member_label("suite", &SUITE[m.span.clone()]))
                .collect();
            assert_eq!(
                members,
                [Some("suite"), Some("case"), Some("case"), Some("case")],
                "{lang:?}"
            );
        }
        let cases: &[(&str, Option<&str>)] = &[
            ("describe('a', f)", Some("suite")),
            ("// c\n/* d */ context.only('a', f)", Some("suite")),
            ("suite.skip ('a', f)", Some("suite")),
            ("it('a', f)", Some("case")),
            ("  test.only('a', f)", Some("case")),
            ("specify('a', f)", Some("case")),
            ("it.each('a', f)", None),
            ("describer('a', f)", None),
            ("describe", None),
            ("before(f)", None),
            ("/* open", None),
            ("", None),
        ];
        for &(text, want) in cases {
            assert_eq!(super::test_call_label(text), want, "{text:?}");
            assert_eq!(JS.member_label("suite", text), want, "{text:?}");
        }
        // Only a split suite (a class) is a `suite` container; a class whose
        // text is not a test call keeps its label.
        assert_eq!(JS.container_label(Statement, "describe('a', f)"), None);
        assert_eq!(JS.container_label(Class, "class A {}"), None);
        assert_eq!(TS.container_label(Class, "interface I {}"), Some("interface"));
        // Members of other containers are unaffected.
        assert_eq!(JS.member_label("class", "it('a', f)"), None);
    }

    /// Split suites and cases display their keys with the escapes undone;
    /// anything else, or another language, keeps its key.
    #[test]
    fn suite_and_case_display_names() {
        let cases: &[(&str, &str, Option<&str>)] = &[
            ("suite", "describe('%2Esend(body)')", Some("describe('.send(body)')")),
            (
                "case",
                "describe('res').describe('%2Esend(body)').it%2Eonly('a%2Fb')",
                Some("describe('res').describe('.send(body)').it.only('a/b')"),
            ),
            // An escaped `%` never starts another escape.
            ("case", "it('100%252E')", Some("it('100%2E')")),
            ("case", "it('50%25')", Some("it('50%')")),
            // `%` not followed by one of the escapes stays.
            ("case", "it('%2')", Some("it('%2')")),
            ("case", "it('%')", Some("it('%')")),
            ("case", "it('%23')", Some("it('#')")),
            ("case", "it('%2523')", Some("it('%23')")),
            ("stmt", "app.get('%23x')", Some("app.get('#x')")),
            ("stmt", "app.use(…)#1", None),
            ("case", "it('é%2E')", Some("it('é.')")),
            // Nothing escaped.
            ("suite", "describe('res')", None),
            ("stmt", "app.get('%2E')", Some("app.get('.')")),
            ("class", "A", None),
        ];
        for &(label, name, want) in cases {
            for lang in [JS, TS, Language::Tsx] {
                assert_eq!(lang.display_name(label, name).as_deref(), want, "{label} {name}");
            }
        }
        assert_eq!(Language::Python.display_name("case", "it('%2E')"), None);
        // Round trip with the parser's own keys.
        let src = "describe('a.b/c%d', function(){\n  it('x.y', function(){})\n})\n";
        let e = parse_entities(JS, src).unwrap();
        let shown: Vec<_> = e
            .iter()
            .filter(|e| matches!(e.kind, Class | Method))
            .map(|e| {
                let label = if e.kind == Class { "suite" } else { "case" };
                JS.display_name(label, &e.name).unwrap()
            })
            .collect();
        assert_eq!(shown, ["describe('a.b/c%d')", "describe('a.b/c%d').it('x.y')"]);
        let src = "describe('s', function(){\n  it('x#y', function(){})\n  it('x%23y', function(){})\n})\n";
        let e = parse_entities(JS, src).unwrap();
        let shown: Vec<_> = e
            .iter()
            .filter(|e| e.kind == Method)
            .map(|e| JS.display_name("case", &e.name).unwrap())
            .collect();
        assert_eq!(shown, ["describe('s').it('x#y')", "describe('s').it('x%23y')"]);
    }
}
