//! Token-level merge of one statement both sides edited (bead yonk-ba6r,
//! class `compatible_same_statement` of docs/bench/SAME_ENTITY.md).
//!
//! When both sides change one line (a call, a `var` list) in different
//! tokens, say ours drops an argument and theirs fixes a typo in a string
//! argument of the same call, the line merge has to conflict: it sees two
//! different rewrites of one line. Here each conflict of the unit's line
//! merge (diff3 style, so its base lines are known) is merged again token by
//! token, and the unit merges cleanly only when every conflict does.
//!
//! The token merge is deliberately strict, because a false clean merge is
//! the worst bug Yonk can have:
//!
//! - a conflict must be one line in base, ours and theirs alike (one
//!   statement, with a bounded number of tokens): a conflict where a side
//!   adds, deletes or splits a line stays a conflict;
//! - a string literal or a comment is one token, so two edits inside one
//!   string conflict (except items both sides inserted into a list in that
//!   string, see `string_list`); an unterminated one (a template literal or docstring
//!   that runs past the conflict) gives up;
//! - matching trailing line comments with an extra `// …` or `# …` on one side
//!   take the longer one;
//! - an edit of ours and one of theirs must be separated by at least one base
//!   delimiter (`,`, `;` or a bracket) that neither side changed; edits that
//!   touch, overlap or sit in one expression (`a.b`, `a + b`) conflict,
//!   unless both sides made the very same edit;
//! - a word or literal one side removed must not be one the other side added
//!   (a rename on one side and a new use of the old name on the other);
//! - over the whole unit, a name one side removed, or no longer binds, must
//!   not be one the other side newly uses, in whichever statement; nor a
//!   field or key one side has nowhere any more (`loses_name`, bead
//!   yonk-7wgvu);
//! - separate edits adding the same value conflict when moves or changed
//!   delimiter counts make a shared insertion ambiguous;
//! - a side's line that base has as another statement of the unit is a copy of
//!   that one, and a base line that the side still has as often in its file was
//!   moved, not edited: the other side's edit has no place in such a line
//!   (`replaced`). A line that the side kept in its place, and only added lines
//!   of the same statement above or below, did not move: the result is then
//!   that side's lines with the other side's line in its place (`kept_line`).
//!
//! One pair of edits that touch merges all the same: a TypeScript field one
//! side makes optional (`a?: T`) and the other `readonly`, on the field
//! (`readonly a: T`) or on its type (`a: readonly T[]`), when neither changes
//! anything else on the line (`optional_readonly`, bead yonk-veuqj).
//!
//! Anything that does not qualify returns `None`, and the caller keeps its
//! line merge with the conflict.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use tree_sitter::Node;

use super::line;
use crate::parse::parse_with_tree;
use crate::Language;

mod string_list; // bead yonk-bfca

/// Conflict marker length used for the internal diff3 merge. Long enough
/// that real code does not start a line with it; inputs that do are refused.
const MARKER: usize = 32;

/// The most tokens of a conflict after the prefix a side shares with base:
/// bounds the quadratic token diff.
const MAX_TOKENS: usize = 400;

/// Merge `texts` (base, ours, theirs) of one unit whose line merge
/// conflicts. `Some` only when every conflict merges cleanly token by token.
/// `files`: the whole versions the unit is from.
pub(super) fn merge(
    texts: [&str; 3],
    opts: &line::MergeOptions,
    lang: Language,
    files: [&str; 3],
) -> Option<String> {
    // Only the MVP languages, whose strings and comments the tokenizer
    // knows (Rust raw strings and lifetimes, for one, it does not).
    let known = [
        Language::TypeScript,
        Language::Tsx,
        Language::JavaScript,
        Language::Python,
        Language::Go,
    ];
    if !known.contains(&lang) {
        return None;
    }
    let [b, o, t] = texts;
    // The diff3 renderer ends a last line without newline with one; only
    // merge when the three agree on the final newline (add it, then drop it).
    let ends = texts.map(|s| s.is_empty() || s.ends_with('\n'));
    if ends[0] != ends[1] || ends[0] != ends[2] {
        return None;
    }
    let fix = |s: &str| {
        let mut s = s.to_owned();
        if !ends[0] {
            s.push('\n');
        }
        s
    };
    let (b, o, t) = (fix(b), fix(o), fix(t));
    let size_markers = ['<', '|', '=', '>'].map(|c| c.to_string().repeat(MARKER));
    let marked = |s: &str| {
        s.lines()
            .any(|l| size_markers.iter().any(|m| l.starts_with(m.as_str())))
    };
    if marked(&b) || marked(&o) || marked(&t) {
        return None;
    }
    let diff3 = line::MergeOptions {
        style: line::ConflictStyle::Diff3,
        marker_size: MARKER,
        ..*opts
    };
    let m = line::merge_lines_with_options(&b, &o, &t, &line::Labels::default(), &diff3);
    if m.is_clean() {
        return None;
    }
    let mut out = String::with_capacity(m.text.len());
    let mut lines = m.text.split_inclusive('\n');
    let is = |l: &str, c: usize| l.starts_with(size_markers[c].as_str());
    let mut merged = 0;
    // The name and the line, in `out`, of each field `optional_readonly` merged.
    let mut fields: Vec<(Range<usize>, Range<usize>)> = Vec::new();
    while let Some(l) = lines.next() {
        if !is(l, 0) {
            if is(l, 1) || is(l, 2) || is(l, 3) {
                return None;
            }
            out.push_str(l);
            continue;
        }
        let mut parts: [Vec<&str>; 3] = Default::default();
        let mut part = 0; // ours, base, theirs
        loop {
            let l = lines.next()?;
            if is(l, 1) && part == 0 {
                part = 1;
            } else if is(l, 2) && part == 1 {
                part = 2;
            } else if is(l, 3) && part == 2 {
                break;
            } else if is(l, 0) || is(l, 1) || is(l, 2) || is(l, 3) {
                return None;
            } else {
                parts[part].push(l);
            }
        }
        let [po, pb, pt] = &parts;
        if pb.is_empty() || po.is_empty() || pt.is_empty() {
            return None;
        }
        // One line in base: one statement edited, none removed (a side
        // that deletes the next line while the other edits this one is an
        // overlap the line merge must keep). One line on each side too, or
        // on one side the same statement spread over more lines (bead
        // yonk-nbd5: an item added on a continuation line of a `var` list),
        // where no line break can end a statement.
        if pb.len() != 1 {
            return None;
        }
        match (po.len(), pt.len()) {
            (1, 1) => {}
            (_, 1) if one_statement(po, lang) => {}
            (1, _) if one_statement(pt, lang) => {}
            _ => return None,
        }
        if replaced(pb, po, texts[0], [files[0], files[1]])
            || replaced(pb, pt, texts[0], [files[0], files[2]])
        {
            return None;
        }
        // What a side that only added lines around the base line must give.
        let around = |side: &[&str], other: &[&str]| {
            let at = kept_line(pb, side)?;
            Some([&side[..at], other, &side[at + 1..]].concat().concat())
        };
        let wants = [around(po, pt), around(pt, po)];
        let (pb, po, pt) = (pb.concat(), po.concat(), pt.concat());
        // Items both sides inserted into a list in one string (`string_list`).
        let text = merge_tokens(&pb, &po, &pt, lang, &out)
            .or_else(|| string_list::merge(&pb, &po, &pt, lang))
            .or_else(|| {
                let (text, name) = optional_readonly(&pb, &po, &pt, lang)?;
                let at = out.len();
                fields.push((at + name.start..at + name.end, at..at + text.len()));
                Some(text)
            })?;
        if wants.iter().flatten().any(|want| *want != text) {
            return None;
        }
        out.push_str(&text);
        merged += 1;
    }
    if merged != m.conflicts {
        return None;
    }
    if !ends[0] {
        out.pop()?;
    }
    if loses_name(texts, &out, lang, files) {
        return None;
    }
    if !fields.is_empty() && !are_fields(&out, &fields, lang) {
        return None;
    }
    Some(out)
}

/// Whether a side put another statement where base has the line `was`, rather
/// than edit it: its lines `now` stand in the base `unit` already (a copy of
/// that statement, or it moved here), or its file has `was` as often as base's
/// (it moved away). `files`: base's and the side's. Indentation doesn't count.
/// A side that kept the line here ([`kept_line`]) replaced it only if its file
/// has more of them now, or a line it added is a copy too.
fn replaced(was: &[&str], now: &[&str], unit: &str, files: [&str; 2]) -> bool {
    let trim =
        |lines: &[&str]| -> Vec<String> { lines.iter().map(|l| l.trim().to_owned()).collect() };
    let (was, now) = (trim(was), trim(now));
    // A line of brackets alone is no statement.
    let code = |lines: &[String]| lines.concat().contains(char::is_alphanumeric);
    if was == now || !code(&was) {
        return false;
    }
    let count = |text: &str, run: &[String]| {
        let lines: Vec<&str> = text.lines().map(str::trim).collect();
        lines.windows(run.len()).filter(|w| *w == run).count()
    };
    if let Some(at) = kept_line(&was, &now) {
        let copy = |(i, line): (usize, &String)| {
            let line = std::slice::from_ref(line);
            i != at && code(line) && count(unit, line) > 0
        };
        return count(files[1], &was) > count(files[0], &was) || now.iter().enumerate().any(copy);
    }
    (code(&now) && count(unit, &now) > 0) || count(files[1], &was) >= count(files[0], &was)
}

/// Where the lines `now` of a side hold the one line `was` of base, when the
/// side only added lines above or below it. `None` when it is there twice: then
/// nothing says which one the other side's edit is for.
fn kept_line<T: PartialEq>(was: &[T], now: &[T]) -> Option<usize> {
    let [was] = was else {
        return None;
    };
    let mut at = (0..now.len()).filter(|&i| now[i] == *was);
    let first = at.next()?;
    (now.len() > 1 && at.next().is_none()).then_some(first)
}

/// The line `base` of a TypeScript field that one side only made optional
/// (`a?: T`) and the other only `readonly` (`readonly a: T`, or
/// `a: readonly T[]`), with both edits, and where the field's name is in it.
/// The tokens alone can't tell a field from, say, a parameter: see
/// [`are_fields`].
fn optional_readonly(
    base: &str,
    ours: &str,
    theirs: &str,
    lang: Language,
) -> Option<(String, Range<usize>)> {
    if !matches!(lang, Language::TypeScript | Language::Tsx) {
        return None;
    }
    let b = tokens(base, lang)?;
    // A field that has a `readonly` already, or one named so.
    if b.iter().any(|tok| tok.0 == "readonly") {
        return None;
    }
    let colon = b.iter().position(|tok| tok.0 == ":")?;
    let (name, before) = b.get(..colon)?.split_last()?;
    if name.1 != Kind::Word && !name.0.starts_with(['"', '\'']) {
        return None;
    }
    // Only modifiers stand before the name.
    if before
        .iter()
        .any(|tok| !matches!(tok.1, Kind::Space | Kind::Word))
    {
        return None;
    }
    let o = tokens(ours, lang)?;
    let t = tokens(theirs, lang)?;
    let is_optional = |side: &[(&str, Kind)]| {
        side.len() == b.len()
            && side
                .iter()
                .zip(&b)
                .enumerate()
                .all(|(i, (x, y))| x.0 == if i == colon { "?:" } else { y.0 })
    };
    let readonly = if is_optional(&o) {
        t
    } else if is_optional(&t) {
        o
    } else {
        return None;
    };
    // The only new tokens are `readonly` and the space after it, before a
    // modifier, the name or the type.
    let at = readonly.iter().position(|tok| tok.0 == "readonly")?;
    let (head, rest) = readonly.split_at(at);
    let [_, space, tail @ ..] = rest else {
        return None;
    };
    if space.1 != Kind::Space || space.0.contains(['\n', '\r']) {
        return None;
    }
    let after_colon = b.get(colon + 1..)?;
    let of_type = colon + 1 + after_colon.iter().position(|tok| tok.1 != Kind::Space)?;
    if (at >= colon && at != of_type) || !head.iter().chain(tail).eq(&b) {
        return None;
    }
    let colon = if at < colon { colon + 2 } else { colon };
    let mut text = String::with_capacity(base.len() + "readonly ?".len());
    let mut name = 0..0;
    for (i, tok) in readonly.iter().enumerate() {
        if i == colon {
            text.push('?');
        }
        let start = text.len();
        text.push_str(tok.0);
        if i + 1 == colon {
            name = start..text.len();
        }
    }
    Some((text, name))
}

/// Whether each of `fields`, a name and its line in the unit `merged`, is a
/// field of an interface, an object type or a class, without an initializer,
/// that ends on that line with nothing but a `//` comment after it.
fn are_fields(merged: &str, fields: &[(Range<usize>, Range<usize>)], lang: Language) -> bool {
    // A unit can be a field without what it is in.
    let wraps = [
        ("", ""),
        ("class _ {\n", "\n}\n"),
        ("interface _ {\n", "\n}\n"),
    ];
    wraps.iter().any(|(before, after)| {
        let src = [before, merged, after].concat();
        let Ok(parsed) = parse_with_tree(lang, &src) else {
            return false;
        };
        let root = parsed.tree.root_node();
        let shift = before.len();
        fields.iter().all(|(name, line)| {
            let name = name.start + shift..name.end + shift;
            // The unit may have lost its final newline since.
            let line_end = (line.end + shift).min(shift + merged.len());
            let mut node = root.descendant_for_byte_range(name.start, name.end);
            while let Some(n) = node {
                if matches!(n.kind(), "property_signature" | "public_field_definition") {
                    break;
                }
                node = n.parent();
            }
            let Some(field) = node else {
                return false;
            };
            let named = field.child_by_field_name("name");
            if named.map(|n| n.byte_range()) != Some(name)
                || field.child_by_field_name("value").is_some()
            {
                return false;
            }
            // `None` when the field ends on a later line.
            src.get(field.end_byte()..line_end).is_some_and(|rest| {
                let rest = rest.strip_prefix([';', ',']).unwrap_or(rest).trim();
                rest.is_empty() || rest.starts_with("//")
            })
        })
    })
}

/// How one text uses a name.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct Uses {
    /// Every place it is written, bindings included.
    count: usize,
    /// Whether any of them binds it. Never said of a member.
    bound: bool,
    /// The places that no scope around them binds. 0 for a member.
    free: usize,
}

/// What a name names. The same word in two spaces is two names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Space {
    /// A variable, function, type or package.
    Name,
    Label,
    /// A field, method, object key or argument name, of any object.
    Member,
}

/// The names of one text.
type Names<'a> = HashMap<(Space, &'a str), Uses>;

/// What a word names where it stands, as far as its parent says.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Name,
    Member,
    /// A name that is a member too, or may be one.
    Both,
    /// An expression that names a member if it is a string: `o["name"]`.
    Quoted,
}

/// Whether the merge `merged` of `texts` (base, ours, theirs) newly uses a
/// name of base that one side removed or renamed, or that is still bound but
/// no longer around the new use. The line merge takes edits of different
/// statements without comparing them, so the check is over the whole unit. In
/// doubt yes. Which object a member belongs to is unknown and what sets it may
/// be elsewhere, so a member is lost when the side has it nowhere. Where in its
/// scope a name is bound is not looked at.
///
/// A name that no version of the file (`files`) binds, such as `require`, can't
/// be lost by using it less: as long as the side's file still uses it somewhere,
/// it is there for new code too.
fn loses_name(texts: [&str; 3], merged: &str, lang: Language, files: [&str; 3]) -> bool {
    let whole = std::cell::OnceCell::new();
    let outside = |name: &(Space, &str), side: usize| {
        name.0 == Space::Name
            && whole
                .get_or_init(|| files.map(|text| names(text, lang)))
                .iter()
                .all(|file| {
                    file.as_ref()
                        .is_some_and(|f| !f.get(name).is_some_and(|u| u.bound))
                })
            && whole.get().is_some_and(|files| {
                let uses = files[side].as_ref().and_then(|f| f.get(name));
                uses.is_some_and(|u| u.free > 0)
            })
    };
    // A unit can be a method without its class.
    let wraps: &[(&str, &str)] = match lang {
        Language::Go => &[("", "")],
        Language::Python => &[("", ""), ("class _:\n", "")],
        _ => &[("", ""), ("class _ {\n", "\n}\n")],
    };
    let all = [texts[0], texts[1], texts[2], merged];
    for (before, after) in wraps {
        let wrapped = all.map(|text| [before, text, after].concat());
        let [Some(base), Some(ours), Some(theirs), Some(out)] =
            wrapped.each_ref().map(|text| names(text, lang))
        else {
            continue;
        };
        return base.iter().any(|(name, was)| {
            let of = |names: &Names| names.get(name).copied().unwrap_or_default();
            let (ours, theirs, out) = (of(&ours), of(&theirs), of(&out));
            let lost = |side: Uses| {
                out.count > side.count && !side.bound && (was.bound || side.count == 0)
            };
            // More places without a binding than the two sides' edits explain.
            let unbound = out.free + was.free > ours.free + theirs.free;
            lost(ours) && !outside(name, 1)
                || lost(theirs) && !outside(name, 2)
                || (was.bound && unbound)
        });
    }
    // Not parsed: every word counts, those in strings and comments too.
    let [base, ours, theirs, out] = all.map(words);
    base.intersection(&out)
        .any(|word| !ours.contains(word) || !theirs.contains(word))
}

/// The words of `text`, numbers left out.
fn words(text: &str) -> HashSet<&str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .filter(|word| !word.is_empty() && !word.starts_with(|c: char| c.is_ascii_digit()))
        .collect()
}

/// The names `src` uses, `_` left out. `None` when it doesn't parse.
fn names(src: &str, lang: Language) -> Option<Names<'_>> {
    let parsed = parse_with_tree(lang, src).ok()?;
    let mut out = Names::new();
    let mut cursor = parsed.tree.walk();
    // Each scope's parent, and whether it is a Python class, whose names the
    // scopes inside it don't see. The first scope is its own parent.
    let mut scopes = vec![(0, false)];
    let mut bound = HashSet::new();
    let mut places = Vec::new();
    // Each node with its scope, whether it stands where a name is bound, and
    // its role.
    let mut work = vec![(parsed.tree.root_node(), 0, false, Role::Name)];
    while let Some((node, scope, binds, role)) = work.pop() {
        let kind = node.kind();
        if let Some((space, member)) = spaces(kind, role) {
            let text = src.get(node.byte_range())?;
            if text == "_" {
                continue;
            }
            // What a Python class binds is a member of it.
            if member || (binds && scopes[scope].1) {
                out.entry((Space::Member, text)).or_default().count += 1;
            }
            if let Some(space) = space {
                places.push((scope, (space, text)));
                if binds {
                    bound.insert((scope, (space, text)));
                }
            }
            continue;
        }
        if role != Role::Name && is_string(kind) {
            let text = src.get(node.byte_range())?;
            let text = text.trim_matches(['"', '\'', '`']);
            out.entry((Space::Member, text)).or_default().count += 1;
        }
        let mut inner = scope;
        if opens_scope(node, lang) {
            inner = scopes.len();
            scopes.push((scope, kind == "class_definition"));
        }
        let declares = declares(node);
        cursor.reset(node);
        if !cursor.goto_first_child() {
            continue;
        }
        loop {
            let (kid, field) = (cursor.node(), cursor.field_name());
            if kid.is_named() {
                // A declaration's own name is bound around it.
                let own = field == Some("name")
                    && (kind.ends_with("_declaration") || kind.ends_with("_definition"));
                let scope = if own { scope } else { inner };
                let binds = binds_at(kind, field, kid, binds, declares);
                work.push((kid, scope, binds, role_at(node, field, kid, role)));
            }
            if !cursor.goto_next_sibling() {
                break;
            }
        }
    }
    for &(_, name) in &bound {
        out.entry(name).or_default().bound = true;
    }
    for (scope, name) in places {
        let mut at = scope;
        let free = loop {
            let (parent, class) = scopes[at];
            if (at == scope || !class) && bound.contains(&(at, name)) {
                break false;
            }
            if at == 0 {
                break true;
            }
            at = parent;
        };
        let uses = out.entry(name).or_default();
        uses.count += 1;
        uses.free += usize::from(free);
    }
    Some(out)
}

/// For a node that is one word: the space it is a name in, if it is no mere
/// member, and whether it names a member.
fn spaces(kind: &str, role: Role) -> Option<(Option<Space>, bool)> {
    Some(match kind {
        "label_name" | "statement_identifier" => (Some(Space::Label), false),
        "property_identifier" | "private_property_identifier" | "field_identifier" => (None, true),
        // `{ name }` is the variable and the key.
        "shorthand_property_identifier" | "shorthand_property_identifier_pattern" => {
            (Some(Space::Name), true)
        }
        "identifier" | "type_identifier" | "package_identifier" => match role {
            Role::Member => (None, true),
            Role::Both => (Some(Space::Name), true),
            Role::Name | Role::Quoted => (Some(Space::Name), false),
        },
        _ => return None,
    })
}

fn is_string(kind: &str) -> bool {
    matches!(
        kind,
        "string" | "template_string" | "interpreted_string_literal" | "raw_string_literal"
    )
}

/// The [`Role`] of the child `kid` of `node` in `field`. `role`: the node's
/// own. What an import calls a name in its own module counts as a member.
fn role_at(node: Node, field: Option<&str>, kid: Node, role: Role) -> Role {
    let when = |yes: bool, then: Role| if yes { then } else { Role::Name };
    match node.kind() {
        "attribute" => when(field == Some("attribute"), Role::Member),
        "keyword_argument" | "nested_type_identifier" | "qualified_type" => {
            when(field == Some("name"), Role::Member)
        }
        "keyword_pattern" => when(node.named_child(0) == Some(kid), Role::Member),
        "import_specifier" | "aliased_import" => when(
            field == Some("name") && node.child_by_field_name("alias").is_some(),
            Role::Member,
        ),
        "import_from_statement" => when(field == Some("module_name"), Role::Member),
        // `a.b`
        "dotted_name" if node.named_child(0) == Some(kid) => role,
        "dotted_name" => Role::Member,
        "relative_import" => role,
        // Go: a field of a struct, or a variable in a map.
        "keyed_element" => when(field == Some("key"), Role::Both),
        "literal_element" => role,
        // TS: `private name: T` in a constructor is a field too.
        "required_parameter" | "optional_parameter" => when(
            field == Some("pattern") && kid.prev_sibling().is_some(),
            Role::Both,
        ),
        "pair" | "pair_pattern" => when(field == Some("key"), Role::Quoted),
        "subscript_expression" | "index_expression" => when(field == Some("index"), Role::Quoted),
        "subscript" => when(field == Some("subscript"), Role::Quoted),
        "computed_property_name" => Role::Quoted,
        _ => Role::Name,
    }
}

/// Whether the left side of `node` is new names, not assigned ones, where
/// the syntax has both: `for (const x of y)`, `for x := range y`.
fn declares(node: Node) -> bool {
    match node.kind() {
        "for_in_statement" => node.child_by_field_name("kind").is_some(),
        "range_clause" | "receive_statement" => {
            let mut cursor = node.walk();
            let found = node.children(&mut cursor).any(|kid| kid.kind() == ":=");
            found
        }
        _ => false,
    }
}

/// Whether a name standing at the child `kid` of a node of kind `kind`, in
/// `field`, is bound there. `binds`: whether the node itself stands where
/// names are bound. A form left out here counts as a use only.
fn binds_at(kind: &str, field: Option<&str>, kid: Node, binds: bool, declares: bool) -> bool {
    match kind {
        "variable_declarator"
        | "function_declaration"
        | "generator_function_declaration"
        | "function_expression"
        | "generator_function"
        | "function_signature"
        | "class_declaration"
        | "abstract_class_declaration"
        | "class"
        | "interface_declaration"
        | "type_alias_declaration"
        | "enum_declaration"
        | "internal_module"
        | "type_parameter"
        | "var_spec"
        | "const_spec"
        | "parameter_declaration"
        | "variadic_parameter_declaration"
        | "type_parameter_declaration"
        | "type_spec"
        | "type_alias"
        | "import_spec"
        | "import_statement"
        | "import_from_statement"
        | "function_definition"
        | "class_definition"
        | "default_parameter"
        | "typed_default_parameter"
        | "named_expression" => field == Some("name"),
        "required_parameter" | "optional_parameter" => field == Some("pattern"),
        "arrow_function" | "catch_clause" => field == Some("parameter"),
        "for_in_statement" | "range_clause" | "receive_statement" => {
            declares && field == Some("left")
        }
        "short_var_declaration" | "assignment" | "for_statement" | "for_in_clause" => {
            field == Some("left")
        }
        "type_switch_statement" | "as_pattern" | "except_clause" => field == Some("alias"),
        "labeled_statement" => field == Some("label"),
        "import_specifier" => field == Some("alias") || field == Some("name"),
        "aliased_import" => field == Some("alias"),
        "formal_parameters" | "parameters" | "lambda_parameters" | "import_clause"
        | "named_imports" | "namespace_import" => true,
        // A lone name captures; `a.b` and a class compare.
        "case_pattern" => match kid.kind() {
            "dotted_name" => kid.named_child_count() == 1,
            kind => matches!(kind, "splat_pattern" | "list_pattern" | "tuple_pattern"),
        },
        // What a pattern holds is bound if the pattern is.
        "pair_pattern" => binds && field == Some("value"),
        "assignment_pattern" | "object_assignment_pattern" => binds && field == Some("left"),
        "typed_parameter" => binds && field != Some("type"),
        "object_pattern"
        | "array_pattern"
        | "rest_pattern"
        | "expression_list"
        | "pattern_list"
        | "tuple_pattern"
        | "list_pattern"
        | "list_splat_pattern"
        | "dictionary_splat_pattern"
        | "splat_pattern"
        | "as_pattern_target"
        | "dotted_name" => binds,
        _ => false,
    }
}

/// Whether names bound in `node` are unknown around it. The block that is a
/// function's body shares the scope of its parameters.
fn opens_scope(node: Node, lang: Language) -> bool {
    let kind = node.kind();
    match lang {
        Language::Python => matches!(
            kind,
            "function_definition"
                | "lambda"
                | "class_definition"
                | "list_comprehension"
                | "set_comprehension"
                | "dictionary_comprehension"
                | "generator_expression"
        ),
        Language::Go => match kind {
            "block" => !node.parent().is_some_and(|p| is_function(p.kind())),
            "if_statement"
            | "for_statement"
            | "expression_switch_statement"
            | "type_switch_statement"
            | "expression_case"
            | "type_case"
            | "default_case"
            | "communication_case"
            | "function_type" => true,
            _ => is_function(kind),
        },
        _ => match kind {
            "statement_block" => !node.parent().is_some_and(|p| is_function(p.kind())),
            "for_statement"
            | "for_in_statement"
            | "catch_clause"
            | "switch_body"
            | "class"
            | "class_declaration"
            | "abstract_class_declaration"
            | "function_type"
            | "constructor_type"
            | "function_signature"
            | "method_signature"
            | "abstract_method_signature"
            | "call_signature"
            | "construct_signature" => true,
            _ => is_function(kind),
        },
    }
}

/// Whether a JS, TS or Go node of this kind is a function with a body.
fn is_function(kind: &str) -> bool {
    matches!(
        kind,
        "function_declaration"
            | "generator_function_declaration"
            | "function_expression"
            | "generator_function"
            | "arrow_function"
            | "method_definition"
            | "method_declaration"
            | "func_literal"
    )
}

/// Whether `lines` (two or more) are one statement spread over them: no
/// line before the last ends a statement, and no `;` ends one inside.
///
/// In TS/JS and Go a line may only end, before its line break, with `,`, an
/// opening bracket or an operator (not `++` or `--`): after those neither
/// JS's automatic semicolon insertion nor Go's semicolon rule can end the
/// statement there. In Python the line break must be inside brackets (or
/// after a `\`). A comment at the end of a line, a string or comment that
/// spans lines, and a `;` anywhere but at the very end all give up.
fn one_statement(lines: &[&str], lang: Language) -> bool {
    if lines.len() < 2 {
        return false;
    }
    let python = lang == Language::Python;
    let mut depth = 0i64;
    for (i, line) in lines.iter().enumerate() {
        let Some(toks) = tokens(line, lang) else {
            return false;
        };
        let code: Vec<&str> = toks
            .iter()
            .filter(|t| t.1 != Kind::Space)
            .map(|t| t.0)
            .collect();
        let last_line = i + 1 == lines.len();
        for (k, tok) in code.iter().enumerate() {
            match *tok {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => depth -= 1,
                ";" if !(last_line && k + 1 == code.len()) => return false,
                _ => {}
            }
            if depth < 0 {
                return false;
            }
        }
        if last_line {
            break;
        }
        let Some(end) = code.last() else {
            return false;
        };
        let comment = end.starts_with('#') || end.starts_with("//") || end.starts_with("/*");
        if comment {
            return false;
        }
        let continues = if python {
            depth > 0 || *end == "\\"
        } else {
            let op = end.chars().all(|c| "+-*/%=<>!&|^~?:".contains(c));
            matches!(*end, "," | "(" | "[" | "{" | ".")
                || (op && !end.ends_with("++") && !end.ends_with("--"))
        };
        if !continues {
            return false;
        }
    }
    true
}

/// What a token is, for the separation and rename rules.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Space,
    Word,
    /// `,` `;` or a bracket: what separates list items and statements.
    Delim,
    Other,
}

/// Split `s` into tokens: runs of whitespace, words (identifiers and
/// numbers), whole string literals, whole comments, runs of operator
/// characters and single punctuation. `None` on an unterminated string or
/// comment.
fn tokens(s: &str, lang: Language) -> Option<Vec<(&str, Kind)>> {
    let python = lang == Language::Python;
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < s.len() {
        let rest = &s[i..];
        let c = rest.chars().next()?;
        let (len, kind) = if c.is_whitespace() {
            (span(rest, char::is_whitespace), Kind::Space)
        } else if c.is_alphanumeric() || c == '_' || c == '$' {
            let word = |ch: char| ch.is_alphanumeric() || ch == '_' || ch == '$';
            (span(rest, word), Kind::Word)
        } else if (python && c == '#') || rest.starts_with("//") {
            (rest.find('\n').unwrap_or(rest.len()), Kind::Other)
        } else if !python && rest.starts_with("/*") {
            (rest[2..].find("*/")? + 4, Kind::Other)
        } else if python && (rest.starts_with("\"\"\"") || rest.starts_with("'''")) {
            (rest[3..].find(&rest[..3])? + 6, Kind::Other)
        } else if c == '"' || c == '\'' || c == '`' {
            (string(bytes, i)?, Kind::Other)
        } else if "+-*/%=<>!&|^~?:".contains(c) {
            (span(rest, |ch| "+-*/%=<>!&|^~?:".contains(ch)), Kind::Other)
        } else if ",;()[]{}".contains(c) {
            (1, Kind::Delim)
        } else {
            (c.len_utf8(), Kind::Other)
        };
        out.push((&s[i..i + len], kind));
        i += len;
    }
    Some(out)
}

/// Byte length of the leading run of `s` whose chars satisfy `f`.
fn span(s: &str, f: impl Fn(char) -> bool) -> usize {
    s.find(|c: char| !f(c)).unwrap_or(s.len())
}

/// Byte length of the string literal opening at `bytes[at]`. A `'` or `"`
/// string may not span lines; a backtick one may. `None` when unterminated.
fn string(bytes: &[u8], at: usize) -> Option<usize> {
    let quote = bytes[at];
    let mut i = at + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'\n' if quote != b'`' => return None,
            c if c == quote => return Some(i + 1 - at),
            _ => i += 1,
        }
    }
    None
}

/// One side's edit: base tokens `a0..a1` became the side's `b0..b1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Hunk {
    a0: usize,
    a1: usize,
    b0: usize,
    b1: usize,
}

/// Hunks turning `a` into `b`, in order, from a longest common subsequence
/// of the tokens. `None` when what follows the common prefix is too long.
fn diff(a: &[(&str, Kind)], b: &[(&str, Kind)]) -> Option<Vec<Hunk>> {
    // Only the common prefix is trimmed: the table below then matches each
    // token as early as it can, so text a side appended after an edit (a new
    // list item) stays a hunk of its own, after the tokens it follows.
    let pre = a.iter().zip(b).take_while(|(x, y)| x.0 == y.0).count();
    let (am, bm) = (&a[pre..], &b[pre..]);
    if am.len() > MAX_TOKENS || bm.len() > MAX_TOKENS {
        return None;
    }
    let (n, m) = (am.len(), bm.len());
    // lcs[i][j]: LCS length of am[i..] and bm[j..].
    let w = m + 1;
    let mut lcs = vec![0u16; (n + 1) * w];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i * w + j] = if am[i].0 == bm[j].0 {
                lcs[(i + 1) * w + j + 1] + 1
            } else {
                lcs[(i + 1) * w + j].max(lcs[i * w + j + 1])
            };
        }
    }
    let mut hunks = Vec::new();
    let (mut i, mut j) = (0, 0);
    let mut open: Option<(usize, usize)> = None;
    while i < n || j < m {
        if i < n && j < m && am[i].0 == bm[j].0 && lcs[i * w + j] == lcs[(i + 1) * w + j + 1] + 1 {
            if let Some((a0, b0)) = open.take() {
                hunks.push(Hunk {
                    a0: a0 + pre,
                    a1: i + pre,
                    b0: b0 + pre,
                    b1: j + pre,
                });
            }
            i += 1;
            j += 1;
            continue;
        }
        open.get_or_insert((i, j));
        // On a tie, drop base's token before taking the side's: the side's
        // matching tokens then pair up with base's as early as they can.
        if j < m && (i == n || lcs[i * w + j + 1] > lcs[(i + 1) * w + j]) {
            j += 1;
        } else {
            i += 1;
        }
    }
    if let Some((a0, b0)) = open {
        hunks.push(Hunk {
            a0: a0 + pre,
            a1: n + pre,
            b0: b0 + pre,
            b1: m + pre,
        });
    }
    Some(hunks)
}

fn segments<'a>(comment: &'a str, opener: &str) -> Vec<&'a str> {
    comment
        .split(opener)
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect()
}

/// True when theirs appended a second line comment, false when ours did.
fn comment_extension(
    b: &[(&str, Kind)],
    x: &[(&str, Kind)],
    y: &[(&str, Kind)],
    lang: Language,
) -> Option<bool> {
    let opener = if lang == Language::Python { "#" } else { "//" };
    let ((cx, _), px) = x.split_last()?;
    let ((cy, _), py) = y.split_last()?;
    if px != py || !cx.starts_with(opener) || !cy.starts_with(opener) {
        return None;
    }
    let theirs = cy.len() > cx.len();
    let (short, long) = if theirs { (*cx, *cy) } else { (*cy, *cx) };
    let rest = long.strip_prefix(short)?;
    if !rest.starts_with([' ', '\t']) || !rest.trim_start().starts_with(opener) {
        return None;
    }
    // Compare comment content independently of edits to adjacent whitespace.
    // A missing segment could be a deletion competing with a rewrite.
    let kept = segments(short, opener);
    if b.last().is_some_and(|(base, _)| {
        base.starts_with(opener) && segments(base, opener).len() > kept.len()
    }) {
        return None;
    }
    segments(long, opener).starts_with(&kept).then_some(theirs)
}

/// The line tokenizer cannot distinguish regexes from division, nested
/// templates, or escaped delimiters in Python triple-quoted strings.
fn unambiguous(text: &str, lang: Language) -> bool {
    match lang {
        Language::Go => !text.contains("\\`"),
        Language::Python => {
            !text.contains("\"\"\"")
                && !text.contains("'''")
                && !["r\"", "r'", "R\"", "R'"]
                    .iter()
                    .any(|pat| text.contains(pat))
        }
        _ => !text.contains('/') && !text.contains("${"),
    }
}

fn merge_tokens(
    base: &str,
    ours: &str,
    theirs: &str,
    lang: Language,
    prefix: &str,
) -> Option<String> {
    let b = tokens(base, lang)?;
    let o = tokens(ours, lang)?;
    let t = tokens(theirs, lang)?;
    let ho = diff(&b, &o)?;
    let ht = diff(&b, &t)?;
    let mut in_code = None;
    // Theirs' hunks that ours made too, the same way: taken once. One side
    // may instead extend the other's trailing line comment; take the longer.
    let mut same = vec![false; ht.len()];
    let mut take_theirs: Vec<Option<usize>> = vec![None; ho.len()];
    for (k, y) in ht.iter().enumerate() {
        for (i, x) in ho.iter().enumerate() {
            if x.a0 != y.a0 || x.a1 != y.a1 {
                continue;
            }
            let (ox, ty) = (&o[x.b0..x.b1], &t[y.b0..y.b1]);
            if ox == ty {
                same[k] = true;
                break;
            }
            let Some(theirs_longer) = comment_extension(&b[x.a0..x.a1], ox, ty, lang) else {
                continue;
            };
            let before_comment = |line: &str, toks: &[(&str, Kind)]| {
                let len: usize = toks.iter().map(|tok| tok.0.len()).sum();
                unambiguous(&line[..len], lang)
            };
            if *in_code
                .get_or_insert_with(|| unambiguous(prefix, lang) && tokens(prefix, lang).is_some())
                && before_comment(ours, &o[..x.b1 - 1])
                && before_comment(theirs, &t[..y.b1 - 1])
            {
                same[k] = true;
                if theirs_longer {
                    take_theirs[i] = Some(k);
                }
                break;
            }
        }
    }
    let ho_own: Vec<&Hunk> = ho
        .iter()
        .filter(|x| {
            !ht.iter()
                .zip(&same)
                .any(|(y, s)| *s && x.a0 == y.a0 && x.a1 == y.a1)
        })
        .collect();
    let ht_own: Vec<&Hunk> = ht
        .iter()
        .zip(&same)
        .filter(|(_, s)| !**s)
        .map(|(y, _)| y)
        .collect();
    // One side's edits may all be the other's too (both made one edit,
    // ours made another next to it): the result is then that other side.
    //
    // Every hunk of one side apart from every hunk of the other, by a base
    // delimiter (`,` `;` or a bracket) that neither touched: `a.b` edited to
    // `c.b` and to `a.d` is one expression, not two items.
    let apart = |x: &Hunk, y: &Hunk| {
        let (first, second) = if x.a0 <= y.a0 { (x, y) } else { (y, x) };
        first.a1 <= second.a0
            && b[first.a1..second.a0]
                .iter()
                .any(|tok| tok.1 == Kind::Delim)
    };
    for x in &ho {
        for (y, s) in ht.iter().zip(&same) {
            if *s && x.a0 == y.a0 && x.a1 == y.a1 {
                continue;
            }
            if !apart(x, y) {
                return None;
            }
        }
    }
    // A shared deletion can still be one half of a move. Count every
    // removal, but compare only additions we will apply independently.
    fn values<'a>(tokens: &[(&'a str, Kind)]) -> HashSet<&'a str> {
        tokens
            .iter()
            .filter(|x| x.1 == Kind::Word || x.0.starts_with(['"', '\'', '`']))
            .map(|x| x.0)
            .collect()
    }
    let delimiters = |tokens: &[(&str, Kind)]| tokens.iter().filter(|x| x.1 == Kind::Delim).count();
    let changes = |side: &[(&str, Kind)], all: &[Hunk], own: &[&Hunk]| {
        let mut removed = HashSet::new();
        let mut added = HashSet::new();
        let mut resized = HashSet::new();
        for h in all {
            let before = &b[h.a0..h.a1];
            let after = &side[h.b0..h.b1];
            let old = values(before);
            let new = values(after);
            removed.extend(old.difference(&new).map(|w| (*w).to_owned()));
            if own.contains(&h) {
                let changed = delimiters(before) != delimiters(after);
                for w in new.difference(&old) {
                    added.insert((*w).to_owned());
                    if changed {
                        resized.insert((*w).to_owned());
                    }
                }
            }
        }
        (removed, added, resized)
    };
    let (o_out, o_in, o_resized) = changes(&o, &ho, &ho_own);
    let (t_out, t_in, t_resized) = changes(&t, &ht, &ht_own);
    if !o_out.is_disjoint(&t_in) || !t_out.is_disjoint(&o_in) {
        return None;
    }
    // A shared insertion may look like two separate edits after a move
    // or deletion. Allow independent replacements such as two True flags.
    let moved = !o_out.is_disjoint(&o_in) || !t_out.is_disjoint(&t_in);
    if o_in
        .intersection(&t_in)
        .any(|w| moved || o_resized.contains(w) || t_resized.contains(w))
    {
        return None;
    }
    // Apply both sides' hunks to base, in base order.
    let mut all: Vec<(&Hunk, &[(&str, Kind)])> = ho
        .iter()
        .enumerate()
        .map(|(i, h)| match take_theirs[i] {
            Some(k) => (&ht[k], t.as_slice()),
            None => (h, o.as_slice()),
        })
        .collect();
    all.extend(ht_own.iter().map(|h| (*h, t.as_slice())));
    all.sort_by_key(|(h, _)| (h.a0, h.a1));
    let mut out = String::with_capacity(base.len() + ours.len().max(theirs.len()));
    let mut pos = 0;
    for (h, side) in all {
        if h.a0 < pos {
            return None;
        }
        b[pos..h.a0].iter().for_each(|x| out.push_str(x.0));
        side[h.b0..h.b1].iter().for_each(|x| out.push_str(x.0));
        pos = h.a1;
    }
    b[pos..].iter().for_each(|x| out.push_str(x.0));
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(lang: Language, b: &str, o: &str, t: &str) -> Option<String> {
        let texts = [b, o, t];
        merge(texts, &line::MergeOptions::default(), lang, texts)
    }

    #[test]
    fn shared_deletions_and_ambiguous_insertions() {
        for (b, o, t) in [
            (
                "call(b0, b1x + b1y, b2, b3, b4)",
                "call(b1x + b1y, b2, b3, b4)",
                "call(b1x + b1y, b0, b2, b3, b4)",
            ),
            (
                "call(b0, b1, b2, b3, b4, b5)",
                "call(b1, shared, b2, b3, b4, b5)",
                "call(b0, b1, shared, b2, b3, b4, b5)",
            ),
            ("call(1, b, 's')", "call(1, b)", "call('s', b)"),
            (
                "call(a, b, c, d, e)",
                "call(b, c, d, e, a)",
                "call(b, c, d, e)",
            ),
            ("call(x, b, 'z')", "call(b, s, 'z')", "call(x, b, s)"),
            ("call(a, b, c)", "call(a, s, c)", "call(a, b, s, c)"),
        ] {
            for (x, y) in [(o, t), (t, o)] {
                assert_eq!(js(b, x, y), None, "{b} / {x} / {y}");
            }
        }
    }

    #[test]
    fn independent_flag_replacements() {
        assert_eq!(
            run(
                Language::Python,
                "f(p=False, q=False)",
                "f(p=True, q=False)",
                "f(p=False, q=True)"
            )
            .as_deref(),
            Some("f(p=True, q=True)")
        );
    }

    fn js(b: &str, o: &str, t: &str) -> Option<String> {
        run(Language::JavaScript, b, o, t)
    }

    /// Compatible edits of one statement merge; the table also checks the
    /// line merge conflicts on each, so the case is a real leftover.
    #[test]
    fn merges_compatible_edits_of_one_statement() {
        let cases: &[(&str, Language, &str, &str, &str, &str)] = &[
            (
                "chart.js: drop an argument, fix a typo in the string",
                Language::JavaScript,
                "f() {\n  notify('destory', [this, d]);\n}\n",
                "f() {\n  notify('destory', [this]);\n}\n",
                "f() {\n  notify('destroy', [this, d]);\n}\n",
                "f() {\n  notify('destroy', [this]);\n}\n",
            ),
            (
                "both make one edit, ours makes another",
                Language::JavaScript,
                "var a = require('../'), request = require('./support/http');\n",
                "var a = require('../'), request = require('supertest'), c = require('c');\n",
                "var a = require('../'), request = require('supertest');\n",
                "var a = require('../'), request = require('supertest'), c = require('c');\n",
            ),
            (
                "different arguments of one call",
                Language::TypeScript,
                "const x = f(a, b, c);\n",
                "const x = f(a2, b, c);\n",
                "const x = f(a, b, c3);\n",
                "const x = f(a2, b, c3);\n",
            ),
            (
                "python: keyword argument and callee",
                Language::Python,
                "def g():\n    return call(x, flag=True)\n",
                "def g():\n    return call2(x, flag=True)\n",
                "def g():\n    return call(x, flag=False)\n",
                "def g():\n    return call2(x, flag=False)\n",
            ),
            (
                "go: two items of one list, no final newline",
                Language::Go,
                "var xs = []int{1, 2, 3}",
                "var xs = []int{10, 2, 3}",
                "var xs = []int{1, 2, 30}",
                "var xs = []int{10, 2, 30}",
            ),
        ];
        for (name, lang, b, o, t, want) in cases {
            let line = line::merge_lines(b, o, t, &line::Labels::default());
            assert!(!line.is_clean(), "{name}: the line merge must conflict");
            assert_eq!(run(*lang, b, o, t).as_deref(), Some(*want), "{name}");
        }
    }

    /// One side may extend the other's trailing line comment with another
    /// line comment. The merged statement takes the longer comment.
    #[test]
    fn merges_a_trailing_comment_one_side_extended() {
        let cases: &[(&str, Language, &str, &str, &str, &str)] = &[
            (
                "go: matching spaces",
                Language::Go,
                "f()\n",
                "f()  // a\n",
                "f()  // a // b\n",
                "f()  // a // b\n",
            ),
            (
                "go: theirs extends an added trailing comment",
                Language::Go,
                "func f() {\n\tdefer f.Close()\n}\n",
                "func f() {\n\tdefer f.Close() //nolint:errcheck\n}\n",
                "func f() {\n\tdefer f.Close() //nolint:errcheck // why\n}\n",
                "func f() {\n\tdefer f.Close() //nolint:errcheck // why\n}\n",
            ),
            (
                "go: both replace an old comment",
                Language::Go,
                "func f() {\n\tdefer f.Close() // old\n}\n",
                "func f() {\n\tdefer f.Close() //nolint:errcheck\n}\n",
                "func f() {\n\tdefer f.Close() //nolint:errcheck // why\n}\n",
                "func f() {\n\tdefer f.Close() //nolint:errcheck // why\n}\n",
            ),
            (
                "python: an extended noqa comment",
                Language::Python,
                "def f():\n    value = call()\n",
                "def f():\n    value = call()  # noqa: E501\n",
                "def f():\n    value = call()  # noqa: E501  # long URL\n",
                "def f():\n    value = call()  # noqa: E501  # long URL\n",
            ),
            (
                "go: theirs also edits an argument",
                Language::Go,
                "func f() {\n\tcheck(f, mode)\n}\n",
                "func f() {\n\tcheck(f, mode) //nolint:errcheck\n}\n",
                "func f() {\n\tcheck(f, other) //nolint:errcheck // why\n}\n",
                "func f() {\n\tcheck(f, other) //nolint:errcheck // why\n}\n",
            ),
        ];
        for (name, lang, b, o, t, want) in cases {
            let line = line::merge_lines(b, o, t, &line::Labels::default());
            assert!(!line.is_clean(), "{name}: the line merge must conflict");
            assert_eq!(run(*lang, b, o, t).as_deref(), Some(*want), "{name}");
            assert_eq!(
                run(*lang, b, t, o).as_deref(),
                Some(*want),
                "{name} (swapped; ours is longer)"
            );
        }
    }

    /// Bead yonk-nbd5: one side spreads the statement over more lines (an
    /// item on a continuation line), the other edits a token apart from it.
    #[test]
    fn merges_a_statement_one_side_spread_over_lines() {
        let cases: &[(&str, Language, &str, &str, &str, &str)] = &[
            (
                "express 097cd0c shape: var list item on a continuation line",
                Language::JavaScript,
                "var a = require('a'), b = require('./b');\n",
                "var a = require('a'), b = require('./b'),\n  c = require('c');\n",
                "var a = require('a'), b = require('b2');\n",
                "var a = require('a'), b = require('b2'),\n  c = require('c');\n",
            ),
            (
                "call arguments split after a comma",
                Language::TypeScript,
                "const x = f(a, b, c);\n",
                "const x = f(a, b,\n  c, d);\n",
                "const x = f(a2, b, c);\n",
                "const x = f(a2, b,\n  c, d);\n",
            ),
            (
                "python: inside brackets",
                Language::Python,
                "def g():\n    return call(x, flag=True)\n",
                "def g():\n    return call(x,\n                flag=True, more=1)\n",
                "def g():\n    return call2(x, flag=True)\n",
                "def g():\n    return call2(x,\n                flag=True, more=1)\n",
            ),
            (
                "go: a list over two lines",
                Language::Go,
                "var xs = []int{1, 2, 3}\n",
                "var xs = []int{1, 2,\n\t3, 4}\n",
                "var xs = []int{10, 2, 3}\n",
                "var xs = []int{10, 2,\n\t3, 4}\n",
            ),
        ];
        for (name, lang, b, o, t, want) in cases {
            let line = line::merge_lines(b, o, t, &line::Labels::default());
            assert!(!line.is_clean(), "{name}: the line merge must conflict");
            assert_eq!(run(*lang, b, o, t).as_deref(), Some(*want), "{name}");
            assert_eq!(
                run(*lang, b, t, o).as_deref(),
                Some(*want),
                "{name} (swapped)"
            );
        }
    }

    /// A multi-line side that adds a statement, or whose line break may end
    /// one, stays a conflict.
    #[test]
    fn refuses_spread_lines_that_may_add_a_statement() {
        let cases: &[(&str, Language, &str, &str, &str)] = &[
            (
                "a new statement on the next line",
                Language::JavaScript,
                "f(a, b);\n",
                "f(a, b);\ng(c);\n",
                "f(a2, b);\n",
            ),
            (
                "a line that ends a statement (ASI)",
                Language::JavaScript,
                "x = f(a, b);\n",
                "x = f(a, b)\ny = 2;\n",
                "x = f(a2, b);\n",
            ),
            (
                "a return before the break",
                Language::JavaScript,
                "return f(a, b);\n",
                "return\n  f(a, b, c);\n",
                "return f(a2, b);\n",
            ),
            (
                "a semicolon inside the spread lines",
                Language::JavaScript,
                "f(a, b);\n",
                "f(a,\n  b); g(c,\n  d);\n",
                "f(a2, b);\n",
            ),
            (
                "a comment at the end of a line",
                Language::JavaScript,
                "f(a, b);\n",
                "f(a, // why\n  b, c);\n",
                "f(a2, b);\n",
            ),
            (
                "python: a break outside brackets",
                Language::Python,
                "def g():\n    x = call(a, b)\n",
                "def g():\n    x = call(a, b),\n    y = 2\n",
                "def g():\n    x = call(a2, b)\n",
            ),
            (
                "go: a break after an identifier",
                Language::Go,
                "x := f(a, b)\n",
                "x := f(a, b)\ny := 2\n",
                "x := f(a2, b)\n",
            ),
            (
                "both sides spread",
                Language::JavaScript,
                "f(a, b, c);\n",
                "f(a,\n  b, c);\n",
                "f(a, b,\n  c2);\n",
            ),
        ];
        for (name, lang, b, o, t) in cases {
            let line = line::merge_lines(b, o, t, &line::Labels::default());
            assert!(!line.is_clean(), "{name}: the line merge must conflict");
            assert_eq!(run(*lang, b, o, t), None, "{name}");
            assert_eq!(run(*lang, b, t, o), None, "{name} (swapped)");
        }
    }

    /// Comment changes other than a whitespace-separated line-comment
    /// extension stay conflicts.
    #[test]
    fn refuses_comment_changes_that_are_not_extensions() {
        let cases: &[(&str, Language, &str, &str, &str)] = &[
            (
                "spaces",
                Language::Go,
                "x := 1 // a // b\n",
                "x := 1  // a\n",
                "x := 1  // a // c\n",
            ),
            (
                "tabs",
                Language::Go,
                "x := 1 // a // b\n",
                "x := 1\t// a\n",
                "x := 1\t// a // c\n",
            ),
            (
                "opener spacing",
                Language::Go,
                "x := 1 //a // b\n",
                "x := 1 // a\n",
                "x := 1 // a // c\n",
            ),
            (
                "different spaces",
                Language::Go,
                "f()\n",
                "f() // a\n",
                "f()  // a // b\n",
            ),
            (
                "go: deletion versus extension",
                Language::Go,
                "defer f.Close() //nolint:errcheck\n",
                "defer f.Close()\n",
                "defer f.Close() //nolint:errcheck // why\n",
            ),
            (
                "js: different extensions",
                Language::JavaScript,
                "f(a);\n",
                "f(a); //nolint:x // why A\n",
                "f(a); //nolint:x // why B\n",
            ),
            (
                "js: two edits in one comment",
                Language::JavaScript,
                "f(a); // one two\n",
                "f(a); // uno two\n",
                "f(a); // one dos\n",
            ),
            (
                "js: a block comment is not a line comment",
                Language::JavaScript,
                "f(a);\n",
                "f(a); /* a */\n",
                "f(a); /* a */ // b\n",
            ),
            (
                "go: an identifier suffix is not an extension",
                Language::Go,
                "defer f.Close()\n",
                "defer f.Close() //nolint:x\n",
                "defer f.Close() //nolint:xy\n",
            ),
            (
                "go: another lint name is not an extension",
                Language::Go,
                "defer f.Close()\n",
                "defer f.Close() //nolint:x\n",
                "defer f.Close() //nolint:x,y\n",
            ),
            (
                "go: different code tokens",
                Language::Go,
                "f(a); // old\n",
                "f(b); // old\n",
                "f(c); // old // why\n",
            ),
            (
                "go: one side shortens base's comment, other extends the long one",
                Language::Go,
                "defer f.Close() //nolint:errcheck // old reason\n",
                "defer f.Close() //nolint:errcheck\n",
                "defer f.Close() //nolint:errcheck // old reason // more\n",
            ),
            (
                "go: one side deletes `// b`, other rewrites it",
                Language::Go,
                "x := 1 // a // b\n",
                "x := 1 // a\n",
                "x := 1 // a // c\n",
            ),
        ];
        for (name, lang, b, o, t) in cases {
            let line = line::merge_lines(b, o, t, &line::Labels::default());
            assert!(!line.is_clean(), "{name}: the line merge must conflict");
            assert_eq!(run(*lang, b, o, t), None, "{name}");
            assert_eq!(run(*lang, b, t, o), None, "{name} (swapped)");
        }
    }

    #[test]
    fn requires_final_line_comment_tokens() {
        for (x, y) in [
            ("/* a */", "/* a */ // why"),
            ("f(b);", "f(b); // why"),
            ("//nolint:x", "//nolint:x\n// why"),
        ] {
            let lang = Language::Go;
            let x = tokens(x, lang).unwrap();
            let y = tokens(y, lang).unwrap();
            assert_eq!(comment_extension(&[], &x, &y, lang), None);
            assert_eq!(comment_extension(&[], &y, &x, lang), None);
        }
    }

    #[test]
    fn refuses_comment_extension_inside_multiline_text() {
        for (lang, start, op, end) in [
            (Language::Go, "return `", "//", "`"),
            (Language::JavaScript, "const x = `", "//", "`;"),
            (Language::JavaScript, "/*", "//", "*/"),
            (Language::JavaScript, "const x = `${`", "//", "`}`;"),
            (Language::Python, "\"\"\"", "#", "\"\"\""),
            (Language::Python, "r\"\"\"", "#", "\"\"\""),
            (Language::JavaScript, "const re = /abc/;", "//", ""),
            (Language::Python, "x = r'abc'", "#", ""),
        ] {
            let make = |tail: &str| format!("{start}\nvalue {op} {tail}\n{end}\n");
            let (b, o, t) = (make("old"), make("a"), make(&format!("a {op} b")));
            assert_eq!(run(lang, &b, &o, &t), None, "{start}");
            assert_eq!(run(lang, &b, &t, &o), None, "{start}");
        }
    }

    /// Overlapping, touching or ambiguous edits stay conflicts.
    #[test]
    fn refuses_overlapping_or_ambiguous_edits() {
        let cases: &[(&str, &str, &str, &str)] = &[
            (
                "same token, different edits",
                "f(a);\n",
                "f(b);\n",
                "f(c);\n",
            ),
            (
                "two edits in one string",
                "f('hello world');\n",
                "f('hullo world');\n",
                "f('hello wurld');\n",
            ),
            ("adjacent tokens", "x = a.b;\n", "x = c.b;\n", "x = a.d;\n"),
            (
                "only whitespace between",
                "f(a b);\n",
                "f(x b);\n",
                "f(a y);\n",
            ),
            (
                "both edit one item, one side further",
                "f(a);\n",
                "f(b, c);\n",
                "f(b);\n",
            ),
            (
                "one expression",
                "x = a + b;\n",
                "x = c + b;\n",
                "x = a + d;\n",
            ),
            (
                "both insert at one place",
                "f(a);\n",
                "f(a, b);\n",
                "f(a, c);\n",
            ),
            (
                "rename vs new use of the old name",
                "g(a, b);\n",
                "g(z, b);\n",
                "g(a, a);\n",
            ),
            (
                "new use of a name the other side removed",
                "h(p, q);\n",
                "h(p, p);\n",
                "h(r, q);\n",
            ),
            (
                "one side deletes the statement",
                "f();\ng(a, b);\nh();\n",
                "f();\nh();\n",
                "f();\ng(a, c);\nh();\n",
            ),
            (
                "two edits in one comment",
                "f(a); // one two\n",
                "f(a); // uno two\n",
                "f(a); // one dos\n",
            ),
            (
                "unterminated template literal",
                "x = `a\n${b}`;\n",
                "x = `a2\n${b}`;\n",
                "x = `a\n${c}`;\n",
            ),
        ];
        for (name, b, o, t) in cases {
            let line = line::merge_lines(b, o, t, &line::Labels::default());
            assert!(!line.is_clean(), "{name}: the line merge must conflict");
            assert_eq!(js(b, o, t), None, "{name}");
        }
    }

    #[test]
    fn refuses_long_conflicts_rust_and_marker_lines() {
        // Ours edits the even lines, theirs the odd ones: one conflict of
        // ten lines, more than one statement.
        let b: String = (0..10).map(|i| format!("  a{i},\n")).collect();
        let edit = |parity: usize, to: &str| -> String {
            b.lines()
                .enumerate()
                .map(|(i, l)| {
                    let l = if i % 2 == parity {
                        l.replace('a', to)
                    } else {
                        l.to_owned()
                    };
                    l + "\n"
                })
                .collect()
        };
        let (o, t) = (edit(0, "x"), edit(1, "y"));
        let wrap = |s: &str| format!("f(\n{s});\n");
        assert_eq!(js(&wrap(&b), &wrap(&o), &wrap(&t)), None, "too many lines");
        for name in ["rust", "java"] {
            if let Some(lang) = Language::from_name(name) {
                assert_eq!(
                    run(lang, "f(a, b);\n", "f(x, b);\n", "f(a, y);\n"),
                    None,
                    "{name}"
                );
            }
        }
        let m = "<".repeat(MARKER);
        assert_eq!(
            js(
                &format!("{m}\nf(a, b);\n"),
                &format!("{m}\nf(x, b);\n"),
                &format!("{m}\nf(a, y);\n")
            ),
            None,
            "a line starting with the internal marker"
        );
        assert_eq!(
            js("f(a, b);", "f(x, b);\n", "f(a, y);"),
            None,
            "mixed final newline"
        );
    }

    /// Every conflict of the unit must merge, or none does.
    #[test]
    fn all_conflicts_or_none() {
        let b = "f(a, b);\nk();\nk();\nk();\ng(c, e);\n";
        let o = "f(x, b);\nk();\nk();\nk();\ng(d, e);\n";
        let t = "f(a, y);\nk();\nk();\nk();\ng(e2, e);\n";
        assert_eq!(js(b, o, t), None);
        let o = "f(x, b);\nk();\nk();\nk();\ng(c2, e);\n";
        let t = "f(a, y);\nk();\nk();\nk();\ng(c, e, 1);\n";
        assert_eq!(
            js(b, o, t).as_deref(),
            Some("f(x, y);\nk();\nk();\nk();\ng(c2, e, 1);\n")
        );
    }

    #[test]
    fn tokenizer_keeps_strings_and_comments_whole() {
        let toks = tokens("a = 'x y' // c d\n", Language::JavaScript).unwrap();
        let texts: Vec<&str> = toks.iter().map(|t| t.0).collect();
        assert_eq!(texts, ["a", " ", "=", " ", "'x y'", " ", "// c d", "\n"]);
        assert!(tokens("f('abc\n", Language::JavaScript).is_none());
        assert!(tokens("x = \"\"\"doc", Language::Python).is_none());
        assert!(tokens("/* open", Language::Go).is_none());
        let py = tokens("x = 1  # note\n", Language::Python).unwrap();
        assert!(py.iter().any(|t| t.0 == "# note"));
    }

    /// [`merge`] of an edit and a formatting, in both side orders.
    fn both(lang: Language, [b, o, t]: [&str; 3]) -> Option<String> {
        let got = run(lang, b, o, t);
        assert_eq!(got, run(lang, b, t, o), "{o} / {t}");
        got
    }

    /// One side renames `lost` in a first statement and both sides edit the
    /// last one, the other side with a new use of `lost` or of another name.
    #[test]
    fn a_name_lost_elsewhere_in_the_unit_conflicts() {
        for (lang, unit) in [
            // A method, as the merge hands it over: without its class.
            (
                Language::TypeScript,
                "  async m(x: X): Y {\n    const [NAME] = x;\n    k();\n    k();\n    f(A, b, C);\n  }\n",
            ),
            (
                Language::Python,
                "    def m(self, x):\n        NAME = x\n        k()\n        k()\n        f(A, b, C)\n",
            ),
            (
                Language::Go,
                "func (r *R) m(x int) {\n\tNAME := x\n\tk()\n\tk()\n\tf(A, b, C)\n}\n",
            ),
            // Does not parse: judged by its words.
            (
                Language::JavaScript,
                "m( {\n  NAME = x;\n  k();\n  k();\n  f(A, b, C);\n",
            ),
        ] {
            let fill = |name: &str, a: &str, c: &str| {
                unit.replace("NAME", name).replace('A', a).replace('C', c)
            };
            let base = fill("lost", "a", "c");
            let side = fill("kept", "a2", "c");
            let texts = |c: &str| both(lang, [&base, &side, &fill("lost", "a", c)]);
            assert_eq!(texts("lost"), None, "{lang:?}");
            assert_eq!(texts("other"), Some(fill("kept", "a2", "other")), "{lang:?}");
        }
    }

    /// Another function still binds the name, but not the one with the new use.
    #[test]
    fn a_name_bound_only_in_a_sibling_function_conflicts() {
        for (lang, unit) in [
            (
                Language::TypeScript,
                "suite(() => {\n  it(() => {\n    const NAME = x;\n    k();\n    k();\n    \
                 f(A, b, C);\n  });\n  it(() => {\n    const lost = 1;\n    g(lost);\n  });\n});\n",
            ),
            (
                Language::Python,
                "def m(x):\n    def one():\n        NAME = x\n        k()\n        k()\n        \
                 f(A, b, C)\n    def two():\n        lost = 1\n        g(lost)\n",
            ),
            (
                Language::Go,
                "func m(x int) {\n\tit(func() {\n\t\tNAME := x\n\t\tk()\n\t\tk()\n\t\t\
                 f(A, b, C)\n\t})\n\tit(func() {\n\t\tlost := 1\n\t\tg(lost)\n\t})\n}\n",
            ),
        ] {
            let fill = |name: &str, a: &str, c: &str| {
                unit.replace("NAME", name)
                    .replace("(A,", &format!("({a},"))
                    .replace('C', c)
            };
            let base = fill("lost", "a", "c");
            let texts = |name: &str, c: &str| {
                both(lang, [&base, &fill(name, "a2", "c"), &fill("lost", "a", c)])
            };
            assert_eq!(texts("kept", "lost"), None, "{lang:?}");
            assert_eq!(
                texts("kept", "other"),
                Some(fill("kept", "a2", "other")),
                "{lang:?}"
            );
            // Still bound around the new use.
            assert_eq!(
                texts("lost", "lost"),
                Some(fill("lost", "a2", "lost")),
                "{lang:?}"
            );
        }
    }

    /// Every way to bind a name, and what only looks like one: how often `n`
    /// is written, and how often without a binding around it.
    #[test]
    fn names_and_bindings() {
        let ts = Language::TypeScript;
        let (go, py) = (Language::Go, Language::Python);
        let uses = |lang, text: &str| {
            let names = names(text, lang).unwrap_or_else(|| panic!("{text} does not parse"));
            let labels = names.get(&(Space::Label, "n"));
            names
                .get(&(Space::Name, "n"))
                .or(labels)
                .map(|u| (u.count, u.free))
        };
        for (lang, text, want) in [
            (ts, "const n = 1;", Some((1, 0))),
            (ts, "const { n, a } = o;", Some((1, 0))),
            (ts, "const { a: [n = 1], ...b } = o;", Some((1, 0))),
            (ts, "const { a, ...n } = o;", Some((1, 0))),
            (ts, "const { a = n } = o;", Some((1, 1))),
            (ts, "const { n: a } = o;", None),
            (ts, "function f(n: A) {}", Some((1, 0))),
            (ts, "function f(a: n) { const n = 1; }", Some((2, 0))),
            (ts, "function f() { if (a) { const n = 1; } }", Some((1, 0))),
            (ts, "function n() {}", Some((1, 0))),
            (ts, "function f() { const n = 1; } n;", Some((2, 1))),
            (ts, "n => { if (n) { n; } }", Some((3, 0))),
            (ts, "class n {}", Some((1, 0))),
            (ts, "const f = n => 1;", Some((1, 0))),
            (ts, "try {} catch (n) {}", Some((1, 0))),
            (ts, "for (const n of o) {}", Some((1, 0))),
            (ts, "for (n of o) {}", Some((1, 1))),
            (ts, "n: for (;;) {}", Some((1, 0))),
            (ts, "import { a as n } from 'x';", Some((1, 0))),
            (ts, "import { n as a } from 'x';", None),
            (ts, "[n] = o; n = 1;", Some((2, 2))),
            (ts, "f(a.n, { n: 1 }, `n`);", None),
            (ts, "f({ n }, `${n}`);", Some((2, 2))),
            (go, "func f() { a, n := g() }", Some((1, 0))),
            (go, "func f() { a, n = g() }", Some((1, 1))),
            (go, "func f() { var a, n int }", Some((1, 0))),
            (go, "func f(a, n int) {}", Some((1, 0))),
            (go, "func f() { for _, n := range a {} }", Some((1, 0))),
            (go, "func f() { for _, n = range a {} }", Some((1, 1))),
            (go, "func f() { switch n := a.(type) {} }", Some((1, 0))),
            (go, "func f() { select { case n := <-c: } }", Some((1, 0))),
            (go, "func f() { a.n(b.n) }", None),
            (go, "func f() {\nn:\n\tfor {}\n}", Some((1, 0))),
            (py, "a, (n, b) = o\n", Some((1, 0))),
            (py, "a.n = o\nn[0] = 1\n", Some((1, 1))),
            (py, "for a, n in o:\n    pass\n", Some((1, 0))),
            (py, "a = [1 for n in o]\n", Some((1, 0))),
            (py, "f(a := 1, (n := 2))\n", Some((1, 0))),
            (py, "f(n=1)\n", None),
            (py, "f(f'{n}', 'n')\n", Some((1, 1))),
            (py, "with a as n:\n    pass\n", Some((1, 0))),
            (
                py,
                "try:\n    pass\nexcept A as n:\n    pass\n",
                Some((1, 0)),
            ),
            (
                py,
                "class A:\n    n = 1\n    def f(self): return n\n",
                Some((2, 1)),
            ),
            (py, "import n.a\n", Some((1, 0))),
            (py, "import a.n\n", None),
            (py, "match a:\n    case n.b:\n        pass\n", Some((1, 1))),
            (py, "from n import n as a\n", None),
            (py, "from a import b as n\n", Some((1, 0))),
            (py, "def f(a: n, b=n, *c): pass\n", Some((2, 2))),
            (py, "def f(a, n: int = 1): pass\n", Some((1, 0))),
            (py, "def f(*n): pass\n", Some((1, 0))),
            (py, "a = lambda n: 1\n", Some((1, 0))),
            (py, "match a:\n    case n:\n        pass\n", Some((1, 0))),
            (py, "match a:\n    case n():\n        pass\n", Some((1, 1))),
        ] {
            assert_eq!(uses(lang, text), want, "{text}");
        }
    }

    /// How often `n` is written as a member or key.
    #[test]
    fn members_and_keys() {
        let ts = Language::TypeScript;
        let (go, py) = (Language::Go, Language::Python);
        for (lang, text, want) in [
            (ts, "a.n = b?.n;", 2),
            (ts, "f({ n: 1, 'n': 2, ['n']: 3 });", 3),
            (ts, "f({ n }); const { n: a } = o;", 2),
            (ts, "const { n } = o;", 1),
            (ts, "o['n'] = o[`n`];", 2),
            (ts, "f({ [n]: n }, o[n], 'n');", 0),
            (ts, "class A { n = 1; #n = 2; m() {} }", 1),
            (ts, "class A { n() {} }", 1),
            (ts, "class A { constructor(private n: B, a: C) {} }", 1),
            (ts, "class A { constructor(n: B) {} }", 0),
            (ts, "const n = 1; f(n);", 0),
            (go, "func f() { a.n(b.n) }", 2),
            (go, "func f() { g(o{n: 1}, o{a: n}) }", 1),
            (go, "func f() { g(m{\"n\": 1}, a[\"n\"], a[n]) }", 2),
            (go, "type A struct { n int }", 1),
            (go, "func f(a p.n) {}", 1),
            (py, "a.n = b.n\n", 2),
            (py, "f(n=1)\n", 1),
            (py, "f({'n': 1, n: 2}, a[\"n\"], a[n], 'n')\n", 2),
            (py, "class A:\n    n = 1\n    def f(self): n = 2\n", 1),
            (py, "class A:\n    def n(self): pass\n", 1),
            (py, "match a:\n    case B(n=c): pass\n", 1),
            (py, "n = 1\nf(n)\n", 0),
        ] {
            let names = names(text, lang).unwrap_or_else(|| panic!("{text} does not parse"));
            let got = names.get(&(Space::Member, "n")).map_or(0, |u| u.count);
            assert_eq!(got, want, "{text}");
        }
    }
}
