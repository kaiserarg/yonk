//! Python language pack.

use super::{
    block_scope, field_text, in_block, leading_start, named_children, owns_lines,
    push_class_nested, push_statement, statement_key, text, Item, LanguagePack, CALLEE_GROUP,
    MAX_BLOCK_DEPTH,
};
use crate::EntityKind;
use tree_sitter::Node;

pub(super) const PACKS: &[&dyn LanguagePack] = &[&Python];

/// `.py`, `.pyi`.
struct Python;

impl LanguagePack for Python {
    fn name(&self) -> &'static str {
        "python"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["py", "pyi"]
    }
    fn grammar(&self) -> tree_sitter::Language {
        tree_sitter_python::LANGUAGE.into()
    }
    fn missed_error(&self, root: Node) -> bool {
        broken_suite(root)
    }
    fn collect(&self, root: Node, src: &str, items: &mut Vec<Item>) {
        collect(root, src, items);
    }
    fn call_key(&self, stmt: Node, src: &str) -> Option<String> {
        call_key(stmt, src)
    }
}

/// Whether the tree has a suite that Python rejects but the grammar takes:
/// one without a statement (`def f():` with no body, an `if x:` right before
/// its `else:`; a comment alone is no body either), or one whose statements
/// don't line up (see [`misaligned`]).
/// Only statements that can hold a suite are entered, never expressions.
fn broken_suite(root: Node) -> bool {
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        let enter = match node.kind() {
            "block" if node.child_count() == 0 => return true,
            "module" | "block" if misaligned(node) => return true,
            "module" | "block" | "decorated_definition" | "function_definition"
            | "class_definition" | "if_statement" | "elif_clause" | "else_clause"
            | "for_statement" | "while_statement" | "try_statement" | "except_clause"
            | "except_group_clause" | "finally_clause" | "with_statement" | "match_statement"
            | "case_clause" => true,
            _ => false,
        };
        if enter && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return false;
            }
        }
    }
}

/// Whether two lines of one suite start at different columns, as they do when
/// a side deletes the `if x:` above a deeper line and keeps the line after it.
/// To Python that is an unexpected indent, or a dedent that matches no outer
/// level; the grammar ends the suite there, so the rest of a method becomes a
/// statement of its class. Of two statements on one line only the first counts.
fn misaligned(suite: Node) -> bool {
    let module = suite.kind() == "module";
    let mut column = module.then_some(0);
    let mut last_row = None;
    let mut cursor = suite.walk();
    for node in suite.named_children(&mut cursor) {
        if node.is_extra() {
            continue;
        }
        let start = node.start_position();
        let new_line = last_row != Some(start.row);
        last_row = Some(node.end_position().row);
        // A byte order mark moves the file's first statement to column 3.
        if !new_line || (module && start.row == 0 && start.column == 3) {
            continue;
        }
        if *column.get_or_insert(start.column) != start.column {
            return true;
        }
    }
    false
}

/// Collect the top-level entities of a `module` node.
fn collect(root: Node, src: &str, items: &mut Vec<Item>) {
    let children = named_children(root);
    for (i, node) in children.iter().enumerate() {
        let start = leading_start(&children, i, src);
        let end = node.end_byte();
        let mut push = |kind, name: &str| {
            items.push(Item {
                kind,
                name: name.to_string(),
                start,
                end,
            })
        };
        // `@decorator` lines are part of a `decorated_definition`.
        let def = if node.kind() == "decorated_definition" {
            match node.child_by_field_name("definition") {
                Some(d) => d,
                None => continue,
            }
        } else {
            *node
        };
        match def.kind() {
            "import_statement" | "import_from_statement" | "future_import_statement" => {
                push(EntityKind::Import, "import");
            }
            "function_definition" => {
                if let Some(name) = field_text(def, "name", src) {
                    push(EntityKind::Function, name);
                }
            }
            "class_definition" => {
                let Some(name) = field_text(def, "name", src) else {
                    continue;
                };
                let members = def
                    .child_by_field_name("body")
                    .map(named_children)
                    .unwrap_or_default();
                push_class_nested(
                    items,
                    name,
                    start,
                    end,
                    &members,
                    src,
                    member_name,
                    nested_members,
                );
            }
            "type_alias_statement" => {
                if let Some(name) = field_text(def, "left", src) {
                    push(EntityKind::Type, name);
                }
            }
            "expression_statement" => {
                // `NAME = value` and `NAME: T = value` at module level.
                let target = def
                    .named_child(0)
                    .filter(|a| a.kind() == "assignment")
                    .and_then(|a| a.child_by_field_name("left"))
                    .filter(|l| l.kind() == "identifier");
                if let Some(target) = target {
                    push(EntityKind::Constant, text(target, src));
                } else {
                    push_statement(items, statement_name(def, src), start, def);
                }
            }
            "if_statement" | "try_statement" | "with_statement" | "for_statement"
            | "while_statement" => {
                let before = items.len();
                blocks(def, "", src, items, 1);
                // An `if` block with no definitions in it (`if __name__ ==
                // "__main__":`) is a keyed statement of its own.
                if items.len() == before && def.kind() == "if_statement" {
                    let key = def
                        .child_by_field_name("condition")
                        .and_then(|c| statement_key(&format!("if {}", text(c, src))));
                    push_statement(items, key, start, def);
                }
            }
            _ => {}
        }
    }
}

/// `n`'s field `f`.
fn field<'t>(n: Node<'t>, f: &str) -> Option<Node<'t>> {
    n.child_by_field_name(f)
}

/// The definitions nested in a top-level compound statement (`if`, `try`,
/// `with`, `for`, `while`), each named after its block
/// (`if TYPE_CHECKING/foo`, `try/except ImportError/foo`,
/// `for name in NAMES/foo`), so wrapping a function in a block or unwrapping
/// it is a rename of the same function, not a delete and an add.
/// `scope` is the enclosing blocks' label ("" at top level).
fn blocks(stmt: Node, scope: &str, src: &str, items: &mut Vec<Item>, depth: usize) {
    if depth > MAX_BLOCK_DEPTH {
        return;
    }
    match stmt.kind() {
        "if_statement" => {
            let Some(cond) = field(stmt, "condition") else {
                return;
            };
            let this = block_scope(scope, &format!("if {}", text(cond, src)));
            if let Some(b) = field(stmt, "consequence") {
                block(b, &this, src, items, depth);
            }
            let mut cursor = stmt.walk();
            for alt in stmt.children_by_field_name("alternative", &mut cursor) {
                let (label, body) = match alt.kind() {
                    "elif_clause" => match field(alt, "condition") {
                        Some(c) => (format!("elif {}", text(c, src)), field(alt, "consequence")),
                        None => continue,
                    },
                    _ => ("else".to_string(), field(alt, "body")),
                };
                if let Some(b) = body {
                    block(b, &block_scope(&this, &label), src, items, depth);
                }
            }
        }
        "try_statement" => {
            let this = block_scope(scope, "try");
            for part in named_children(stmt) {
                let (label, body) = match part.kind() {
                    "block" => {
                        block(part, &this, src, items, depth);
                        continue;
                    }
                    "except_clause" | "except_group_clause" => {
                        // `except (A, B) as e`: the clause's text up to its body.
                        let head: Vec<Node> = named_children(part)
                            .into_iter()
                            .filter(|c| !matches!(c.kind(), "block" | "comment"))
                            .collect();
                        let keyword = if part.kind() == "except_group_clause" {
                            "except*"
                        } else {
                            "except"
                        };
                        let label = match (head.first(), head.last()) {
                            (Some(a), Some(z)) => src
                                .get(a.start_byte()..z.end_byte())
                                .map_or(keyword.to_string(), |t| format!("{keyword} {t}")),
                            _ => keyword.to_string(),
                        };
                        let body = named_children(part)
                            .into_iter()
                            .find(|c| c.kind() == "block");
                        (label, body)
                    }
                    "else_clause" => ("else".to_string(), field(part, "body")),
                    "finally_clause" => (
                        "finally".to_string(),
                        named_children(part)
                            .into_iter()
                            .find(|c| c.kind() == "block"),
                    ),
                    _ => continue,
                };
                if let Some(b) = body {
                    block(b, &block_scope(&this, &label), src, items, depth);
                }
            }
        }
        "with_statement" => {
            let clause = named_children(stmt)
                .into_iter()
                .find(|c| c.kind() == "with_clause");
            let (Some(clause), Some(body)) = (clause, field(stmt, "body")) else {
                return;
            };
            let this = block_scope(scope, &format!("with {}", text(clause, src)));
            block(body, &this, src, items, depth);
        }
        "for_statement" | "while_statement" => {
            // `for x in xs:` / `while cond:`, then an optional `else:`.
            let label = if stmt.kind() == "for_statement" {
                let (Some(left), Some(right)) = (field(stmt, "left"), field(stmt, "right")) else {
                    return;
                };
                format!("for {} in {}", text(left, src), text(right, src))
            } else {
                let Some(cond) = field(stmt, "condition") else {
                    return;
                };
                format!("while {}", text(cond, src))
            };
            let this = block_scope(scope, &label);
            if let Some(b) = field(stmt, "body") {
                block(b, &this, src, items, depth);
            }
            if let Some(b) = field(stmt, "alternative").and_then(|e| field(e, "body")) {
                block(b, &block_scope(&this, "else"), src, items, depth);
            }
        }
        _ => {}
    }
}

/// The functions and classes of one block, named `scope/name`; nested
/// compound statements recurse.
fn block(body: Node, scope: &str, src: &str, items: &mut Vec<Item>, depth: usize) {
    let children = named_children(body);
    for (i, node) in children.iter().enumerate() {
        let def = if node.kind() == "decorated_definition" {
            match node.child_by_field_name("definition") {
                Some(d) => d,
                None => continue,
            }
        } else {
            *node
        };
        let start = leading_start(&children, i, src);
        let end = node.end_byte();
        if matches!(def.kind(), "function_definition" | "class_definition")
            && !owns_lines(src, start, end)
        {
            continue;
        }
        match def.kind() {
            "function_definition" => {
                if let Some(name) = field_text(def, "name", src) {
                    items.push(Item {
                        kind: EntityKind::Function,
                        name: in_block(scope, name),
                        start,
                        end,
                    });
                }
            }
            "class_definition" => {
                let Some(name) = field_text(def, "name", src) else {
                    continue;
                };
                let members = def
                    .child_by_field_name("body")
                    .map(named_children)
                    .unwrap_or_default();
                let name = in_block(scope, name);
                push_class_nested(
                    items,
                    &name,
                    start,
                    end,
                    &members,
                    src,
                    member_name,
                    nested_members,
                );
            }
            "if_statement" | "try_statement" | "with_statement" | "for_statement"
            | "while_statement" => {
                blocks(def, scope, src, items, depth + 1);
            }
            _ => {}
        }
    }
}

/// The name of a class-body statement that becomes its own entity, if it is
/// one: methods, nested classes, and class attributes (`x = 1`, `x: int`).
fn member_name(member: Node, src: &str) -> Option<String> {
    let def = match member.kind() {
        "decorated_definition" => member.child_by_field_name("definition")?,
        _ => member,
    };
    match def.kind() {
        "function_definition" | "class_definition" => {
            field_text(def, "name", src).map(str::to_string)
        }
        // A plain `name = value` or `name: T [= value]`; tuple, attribute
        // and subscript targets stay in the gaps.
        "expression_statement" if def.named_child_count() == 1 => def
            .named_child(0)
            .filter(|a| a.kind() == "assignment")
            .and_then(|a| a.child_by_field_name("left"))
            .filter(|l| l.kind() == "identifier")
            .map(|l| text(l, src).to_string()),
        _ => None,
    }
}

/// The body statements of a class-body member that is itself a class
/// (decorated or not), so its members are split too.
fn nested_members(member: Node) -> Option<Vec<Node>> {
    let def = match member.kind() {
        "decorated_definition" => member.child_by_field_name("definition")?,
        _ => member,
    };
    (def.kind() == "class_definition")
        .then(|| def.child_by_field_name("body").map(named_children))
        .flatten()
}

/// [`statement_name`] of a call that has a key of its own.
fn call_key(stmt: Node, src: &str) -> Option<String> {
    stmt.named_child(0).filter(|e| e.kind() == "call")?;
    statement_name(stmt, src).filter(|key| !key.ends_with(CALLEE_GROUP))
}

/// The key of a module-level expression statement that merges as its own
/// unit ([`EntityKind::Statement`]), if it has a stable one (plain
/// `NAME = value` is a [`EntityKind::Constant`] instead):
///
/// - an assignment to an attribute or subscript, by its target:
///   `app.config["X"] = 1` is `app.config["X"] =`;
/// - an augmented assignment, by target and operator: `__all__ += [...]` is
///   `__all__ +=`;
/// - a call whose first argument is a plain string, by callee and that
///   string: `warnings.filterwarnings("ignore", ...)` is
///   `warnings.filterwarnings('ignore')`.
///
/// A call whose first argument is not a string (`app.register_blueprint(bp)`)
/// is keyed by its callee alone (`app.register_blueprint(…)`,
/// [`CALLEE_GROUP`]), which only the merge keeps, numbered by order.
/// Anything else (tuple targets, `main()`, f-string arguments) has no key
/// and stays interstitial.
fn statement_name(stmt: Node, src: &str) -> Option<String> {
    if stmt.named_child_count() != 1 {
        return None;
    }
    let expr = stmt.named_child(0)?;
    let path = |n: Node| {
        matches!(n.kind(), "identifier" | "attribute" | "subscript")
            .then(|| text(n, src))
            .filter(|t| !t.contains(['(', '\n']))
    };
    match expr.kind() {
        "assignment" => {
            let left = expr.child_by_field_name("left")?;
            if left.kind() == "identifier" {
                return None;
            }
            statement_key(&format!("{} =", path(left)?))
        }
        "augmented_assignment" => {
            let left = path(expr.child_by_field_name("left")?)?;
            let op = text(expr.child_by_field_name("operator")?, src);
            statement_key(&format!("{left} {op}"))
        }
        "call" => {
            let callee = path(expr.child_by_field_name("function")?)?;
            let first = expr.child_by_field_name("arguments")?.named_child(0)?;
            if first.kind() != "string" {
                return statement_key(&format!("{callee}{CALLEE_GROUP}"));
            }
            let mut content = String::new();
            for part in named_children(first) {
                match part.kind() {
                    "string_start" | "string_end" => {}
                    "string_content" => content.push_str(text(part, src)),
                    // An f-string, or an escape we'd have to decode.
                    _ => return None,
                }
            }
            statement_key(&format!("{callee}('{content}')"))
        }
        _ => None,
    }
}
