//! Part of check 5, [`FindingKind::MissingField`]: one side adds a member to a
//! TypeScript enum, a union of literals or a union of object types, the other
//! adds a `switch` that lists the old members and ends in a `never` check:
//! `default: const x: never = s`, `default: s satisfies never`, or
//! `default: return assertNever(s)`. Git merges both clean, but the result no
//! longer compiles (beads yonk-1lp83.100, yonk-1lp83.232 and yonk-1lp83.297).
//!
//! The type must be a top-level enum or type alias of the switch's own file, or
//! a named import, through a relative path, of one that another file of the
//! merge exports where it declares it. A union must be made of plain strings and
//! decimal integers only, and so must the values of an enum, or be implicit
//! after an integer.
//!
//! In a union of object types, as in `switch (s.kind)`, every arm must be
//! written out in the union, with nothing but properties. In each arm the
//! property that the switch reads must be required and a plain string or decimal
//! integer, and the arms must have at least two different ones: TypeScript
//! doesn't narrow by it otherwise.
//!
//! A switch counts only when
//!
//! - its subject is a parameter annotated with exactly that type, or for object
//!   types a property of one, `s.kind`. The parameter is bound once in its
//!   function, not mentioned before the switch, since any mention may narrow it,
//!   and neither it nor a part of it is assigned in the switch,
//! - no `return`, `throw`, `break` or `continue` stands before it in its block
//!   or one around it,
//! - every case is a plain string or integer, or `E.A` or `E["A"]` for an enum,
//! - its `default` starts with a variable of type `never` set to the parameter,
//!   or with `s satisfies never`, alone or in a `return` or a `throw`, or holds
//!   nothing but a call, alone or in a `return` or a `throw`, that passes the
//!   parameter to a function whose parameter there is written `never`,
//! - the clause before `default` can't fall through into it.
//!
//! That function may have any name. It must be a top-level `function` of the
//! switch's own file, or a named import, through a relative path, of one that
//! another file of the merge exports where it declares it. It has one
//! declaration, no type parameters, and only plain names as parameters; the
//! call has only names and plain literals before the subject, and no spread.
//!
//! Anything else, or a name bound twice in a file, is unknown, and unknown gives
//! no finding: the merge driver rejects a clean merge that has one.
//!
//! The base may already check the type in a form that isn't read, and then the
//! merge breaks nothing new. So the switch's file also gives no finding when its
//! base has a possible `never` check that can't be read and that
//!
//! - is in a top-level statement, or a member of a class, that the switch's side
//!   edited or removed: the switch may be that check, rewritten,
//! - is sure to be one, in a top-level statement that names the type, or
//! - passes on a variable, in such a statement, after code there that names
//!   every member that the new switch lists.
//!
//! Sure checks are any `satisfies never`, any variable of type `never`, a method
//! call with `never` in the method's name, and a call anywhere, with an argument,
//! of a function that is found as above, whatever its name, and has a `never`
//! parameter. The other possible checks are a switch as above whose type or
//! function can't be found, and a call or `new`, with an argument, of anything
//! declared in the file or imported that can't be read. That call must be in a
//! `default`, have `never` in its name, or pass a variable, or a property of one,
//! that was mentioned since its declaration, and so may be narrowed:
//! `if (s.kind === "a") return 1; return unreachable(s);`.
//!
//! A switch whose statement or class member the base has, letter for letter, in
//! another file of the merge was only moved, and gives no finding either.
//!
//! Still missed: a `const x: never = s` or `s satisfies never` after another
//! statement of `default`, and a `satisfies` inside a larger expression; a call
//! beside any other statement, such as a `break`;
//! a function that is an arrow function or another `const`, a method, a default
//! export, a `declare function`, exported by `export { f }` or through a barrel,
//! or in a file that neither side changed: `yonk check` passes only changed
//! files, and this check has no reader for the others, so it can't see that the
//! function takes a `never`; `s["kind"]`, `s?.kind`, `s.a.kind` and
//! `never(s.kind)`; arms that are named, imported, generic or an intersection,
//! or that have a method or an index signature; a property that is an enum
//! member, a boolean or itself a union; subjects that are no parameter, such as
//! a local, and optional and defaulted parameters; a switch after any other
//! mention of the parameter; a clause before `default` that ends in anything but
//! a jump, such as an `if` and `else` that both return; types that come through a
//! barrel, a namespace import or a path alias; a call that replaces another call
//! in the `default` of an old switch; a check added to an old switch whose
//! `default` passes an argument to a function or class that can't be read; a new
//! switch in a file where the same side edited a possible check that can't be
//! read, such as any call that passes on a variable it has read before; a check
//! that the base makes without a `never`, such as a return type that a function
//! without a `default` no longer meets, which is reported although it was already
//! broken; a switch that is moved to another file and edited, reported too; and a
//! file that has another such switch that was already broken.
//!
//! No syntax tree is read before the entities show that one side changed an
//! enum or a union, and the other side changed a file that names it beside a
//! `switch` and either a `never`, or a `default` and the name of a function of
//! the merge whose text has a `never`.

use super::keys_ecma::resolves_to;
use super::{
    enum_member_name, mentions, node_field, plain_string, walk, FileAnalysis, Finding, FindingKind,
    MergeSide, BASE, MERGED, OURS, THEIRS,
};
use crate::{EntityKind, Language};
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// The largest integer JavaScript prints exactly.
const MAX_SAFE_INTEGER: i64 = (1 << 53) - 1;

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let files: Vec<&FileAnalysis> = files
        .iter()
        .filter(|f| matches!(f.lang, Language::TypeScript | Language::Tsx))
        .collect();
    // The `never` may be in another file than the `switch`.
    let any = |word: &str| files.iter().any(|f| f.src[MERGED].contains(word));
    if !any("switch") || !any("never") {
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
        let users = users(&files, &helpers, name, side.other().version());
        if !users.is_empty() && !declared_elsewhere(&files, opaque, home, name) {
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
    let mut world = World {
        files: &files,
        opaque,
        modules: HashMap::new(),
    };
    for file in candidates
        .iter()
        .flat_map(|c| c.users.iter().copied().chain([c.home]))
    {
        world.read(file, true);
    }
    let users: BTreeSet<usize> = candidates.iter().flat_map(|c| &c.users).copied().collect();
    for file in world.imported_helpers(&users) {
        world.read(file, false);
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

/// The enums and unions of `f` that version `x` may have added a
/// member to, by their entities alone.
fn changed_types<'s>(f: &'s FileAnalysis, x: usize) -> BTreeSet<&'s str> {
    let mut out = BTreeSet::new();
    if f.src[BASE] == f.src[x] {
        return out;
    }
    let text = |v: usize, span: &Range<usize>| f.src[v].get(span.clone()).unwrap_or("");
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
/// one of `helpers`.
fn users(files: &[&FileAnalysis], helpers: &HashSet<&str>, name: &str, y: usize) -> Vec<usize> {
    let calls = |text: &str| text.contains("default") && helpers.iter().any(|h| mentions(text, h));
    files
        .iter()
        .enumerate()
        .filter(|(_, f)| {
            let merged = f.src[MERGED];
            f.src[y] != f.src[BASE]
                && merged.contains("switch")
                && !merged.contains("@ts-nocheck")
                && mentions(merged, name)
                && (merged.contains("never") || calls(merged))
        })
        .map(|(i, _)| i)
        .collect()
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

/// Whether another file may add to the type or function `name` of file `home`:
/// one with a `declare module` or the like that names it, or, when `home` seems
/// to be a script (whose declarations are global), any that declares the name
/// too.
fn declared_elsewhere(files: &[&FileAnalysis], opaque: &[&str], home: usize, name: &str) -> bool {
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
    if all.chain(opaque.iter().copied()).any(augments) {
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

/// The members of a type, or the values of one property of its arms.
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

/// The properties of one arm of a union of object types, each with its value if
/// it is required and a plain literal.
type Arm<'s> = Vec<(&'s str, Option<Key<'s>>)>;

/// A `switch` on a parameter, or on a property of one, with a `never` check, all
/// of its cases readable.
struct Site<'s> {
    /// The local name of the parameter's type.
    ty: &'s str,
    /// The property of the parameter that it switches on.
    property: Option<&'s str>,
    cases: BTreeSet<Key<'s>>,
    /// The function that `default` passes the subject to: it is a `never` check
    /// only if the parameter there is a `never`. `None` for a variable.
    helper: Option<Helper<'s>>,
    /// The bytes of the statement with the `never` check.
    check: Range<usize>,
    place: Place<'s>,
    /// The line of the `never` check, from 1.
    line: usize,
    /// A comment turns off type errors there.
    silenced: bool,
}

/// The code around a check.
#[derive(Clone, Copy)]
struct Place<'s> {
    /// The member of a class, or else the top-level statement.
    part: &'s str,
    /// The top-level statement.
    whole: &'s str,
    /// `part` up to the check.
    before: &'s str,
}

/// Code that may be a `never` check, but that no [`Site`] describes.
struct Doubt<'s> {
    place: Place<'s>,
    kind: DoubtKind<'s>,
}

#[derive(Clone, Copy)]
enum DoubtKind<'s> {
    /// A check by its own text.
    Sure,
    /// It passes a value to the function or class `callee`, or to a method of
    /// it, and is a check only when that takes a `never`. `None`: to something
    /// without a name, such as a method of `this`.
    Passes {
        callee: Option<&'s str>,
        /// It looks like a check, even if `callee` can't be read.
        likely: bool,
        /// It passes a variable that the code before it may have narrowed.
        narrowed: bool,
    },
}

impl<'s> DoubtKind<'s> {
    fn callee(self) -> Option<&'s str> {
        match self {
            Self::Sure => None,
            Self::Passes { callee, .. } => callee,
        }
    }
}

/// A top-level enum or type alias.
struct TypeDecl<'s> {
    /// Exported by its own statement.
    exported: bool,
    /// `None`: not a type this check can read.
    members: Option<Members<'s>>,
    /// The arms of a union of object types. `None`: not one this check can read.
    objects: Option<Vec<Arm<'s>>>,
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
    doubts: Vec<Doubt<'s>>,
}

impl<'s> Module<'s> {
    fn new(tree: &Tree, src: &'s str) -> Self {
        let mut out = Module::default();
        // Where each name was last mentioned. The walk is in source order, and
        // sees a switch before its operands.
        let mut seen: HashMap<&'s str, usize> = HashMap::new();
        // Where the `default` clauses so far end.
        let mut default_end = 0;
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
                "switch_default" => default_end = default_end.max(node.end_byte()),
                "satisfies_expression"
                | "variable_declarator"
                | "call_expression"
                | "new_expression" => {
                    let in_default = node.start_byte() < default_end;
                    out.add_doubt(node, in_default, &seen, src);
                }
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
            _ => (union_members(node, src), object_union(node, src)),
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

    /// Note `node` if it may be a `never` check that no site has read.
    fn add_doubt(
        &mut self,
        node: Node,
        in_default: bool,
        seen: &HashMap<&'s str, usize>,
        src: &'s str,
    ) {
        let Some(kind) = possible_check(node, in_default, seen, src) else {
            return;
        };
        let start = node.start_byte();
        if self.sites.iter().any(|site| site.check.contains(&start)) {
            return;
        }
        if let Some(place) = place(node, src) {
            self.doubts.push(Doubt { place, kind });
        }
    }

    fn times_bound(&self, name: &str) -> usize {
        self.bound.get(name).copied().unwrap_or(0)
    }
}

/// Whether `text` has every one of `cases`, as code that excludes them does.
fn names_all(text: &str, cases: &BTreeSet<Key>) -> bool {
    cases.iter().all(|case| match case {
        Key::Member(name) => mentions(text, name),
        Key::Str(value) => ['"', '\'', '`']
            .iter()
            .any(|quote| text.split(*quote).any(|part| part == *value)),
        Key::Num(number) => text.contains(&number.to_string()),
    })
}

/// How `node` may be a `never` check, if it may. `seen` is as in [`site`].
fn possible_check<'s>(
    node: Node,
    in_default: bool,
    seen: &HashMap<&'s str, usize>,
    src: &'s str,
) -> Option<DoubtKind<'s>> {
    let is_never = |ty: Node| src.get(ty.byte_range()) == Some("never");
    let callee = match node.kind() {
        "satisfies_expression" => {
            let ty = children(node).pop()?;
            return is_never(ty).then_some(DoubtKind::Sure);
        }
        "variable_declarator" => {
            return is_never(annotated_type(node)?).then_some(DoubtKind::Sure);
        }
        "new_expression" => node.child_by_field_name("constructor")?,
        _ => node.child_by_field_name("function")?,
    };
    let arguments = node.child_by_field_name("arguments")?;
    if arguments.kind() != "arguments" {
        return None;
    }
    let arguments = children(arguments);
    if arguments.is_empty() {
        return None;
    }
    let narrowed = arguments.iter().any(|a| read_before(*a, seen, src));
    if let Some(name) = identifier(callee, src) {
        return Some(DoubtKind::Passes {
            callee: Some(name),
            likely: in_default || names_never(name) || narrowed,
            narrowed,
        });
    }
    if let Some(property) = callee.child_by_field_name("property") {
        if names_never(src.get(property.byte_range())?) {
            return Some(DoubtKind::Sure);
        }
    }
    let mut object = callee;
    while let Some(inner) = object.child_by_field_name("object") {
        object = inner;
    }
    narrowed.then_some(DoubtKind::Passes {
        callee: identifier(object, src),
        likely: true,
        narrowed,
    })
}

/// Whether `argument` is a variable, or a property of one, that the code before
/// it may have narrowed: it was mentioned after it was declared.
fn read_before(argument: Node, seen: &HashMap<&str, usize>, src: &str) -> bool {
    let mut object = argument;
    while matches!(
        object.kind(),
        "parenthesized_expression" | "non_null_expression" | "member_expression"
    ) {
        let Some(inner) = children(object).first().copied() else {
            return false;
        };
        object = inner;
    }
    if object.kind() == "this" {
        return true;
    }
    let Some(name) = identifier(object, src) else {
        return false;
    };
    let Some(&last) = seen.get(name) else {
        return false;
    };
    let mut root = argument;
    while let Some(parent) = root.parent() {
        root = parent;
    }
    let mention = root.descendant_for_byte_range(last, last.saturating_add(name.len()));
    let declares = |mention: Node| {
        let field = match mention.parent()?.kind() {
            "required_parameter" | "optional_parameter" => "pattern",
            "variable_declarator" => "name",
            "arrow_function" => "parameter",
            _ => return None,
        };
        Some(mention.parent()?.child_by_field_name(field) == Some(mention))
    };
    mention.and_then(declares) != Some(true)
}

/// Whether `name` has the word `never`, in any case.
fn names_never(name: &str) -> bool {
    name.to_ascii_lowercase().contains("never")
}

fn place<'s>(check: Node, src: &'s str) -> Option<Place<'s>> {
    let mut node = check;
    let mut member = None;
    loop {
        let parent = node.parent()?;
        match parent.kind() {
            "program" => {
                let whole = node.byte_range();
                let part = member.unwrap_or_else(|| whole.clone());
                return Some(Place {
                    before: src.get(part.start..check.start_byte())?,
                    part: src.get(part)?,
                    whole: src.get(whole)?,
                });
            }
            // The outermost class.
            "class_body" => member = Some(node.byte_range()),
            _ => {}
        }
        node = parent;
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

/// The arms of a type alias for a union of object types that are written out in
/// it and have only properties.
fn object_union<'s>(node: Node, src: &'s str) -> Option<Vec<Arm<'s>>> {
    if node.child_by_field_name("type_parameters").is_some() {
        return None;
    }
    let mut arms = Vec::new();
    let mut stack = vec![node.child_by_field_name("value")?];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "union_type" => stack.extend(children(node).into_iter().rev()),
            "object_type" => arms.push(object_arm(node, src)?),
            _ => return None,
        }
    }
    Some(arms)
}

fn object_arm<'s>(object: Node, src: &'s str) -> Option<Arm<'s>> {
    let mut arm: Arm = Vec::new();
    for property in children(object) {
        if property.kind() != "property_signature" {
            return None;
        }
        let name = enum_member_name(property.child_by_field_name("name")?, src)
            .filter(|n| !n.contains('\\'))?;
        if arm.iter().any(|(known, _)| *known == name) {
            return None;
        }
        let mut cursor = property.walk();
        let optional = property.children(&mut cursor).any(|n| n.kind() == "?");
        let value = annotated_type(property)
            .filter(|ty| !optional && ty.kind() == "literal_type")
            .and_then(|ty| plain_literal(*children(ty).first()?, src));
        arm.push((name, value));
    }
    Some(arm)
}

/// The values of `property` in `arms`: `None` when one is unknown, or when all
/// are the same, since TypeScript doesn't narrow by it then.
fn property_members<'s>(arms: &[Arm<'s>], property: &str) -> Option<Members<'s>> {
    let mut list = Vec::new();
    for arm in arms {
        let (_, value) = arm.iter().find(|(name, _)| *name == property)?;
        let member = ((*value)?, (*value)?);
        if !list.contains(&member) {
            list.push(member);
        }
    }
    (list.len() > 1).then_some(Members {
        is_enum: false,
        list,
    })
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
        let read = subject
            .child_by_field_name("property")
            .filter(|p| p.kind() == "property_identifier")?;
        let text = src.get(read.byte_range())?;
        if text.contains('\\') || subject.child_by_field_name("optional_chain").is_some() {
            return None;
        }
        property = Some(text);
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
                cases.insert(case_key(clause.child_by_field_name("value")?, ty, src)?);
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
    if after_jump(node, function)
        || !bound_once(function, name, src)
        || assigned_in(node, name, src)
    {
        return None;
    }
    Some(Site {
        ty,
        property,
        cases,
        helper,
        check: check.byte_range(),
        place: place(check, src)?,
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
/// `never`: a `const x: never = name` or `name satisfies never` that it starts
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
    if satisfies_never(first, name, src) {
        return Some((first, None));
    }
    if first.kind() != "lexical_declaration" {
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

fn is_value_statement(node: Node) -> bool {
    matches!(
        node.kind(),
        "expression_statement" | "return_statement" | "throw_statement"
    )
}

/// Whether `statement` is `name satisfies never`, or the `return` or `throw` of
/// it.
fn satisfies_never(statement: Node, name: &str, src: &str) -> bool {
    let inner = children(statement);
    let [check] = inner.as_slice() else {
        return false;
    };
    if !is_value_statement(statement) || check.kind() != "satisfies_expression" {
        return false;
    }
    let parts = children(*check);
    let [value, ty] = parts.as_slice() else {
        return false;
    };
    identifier(*value, src) == Some(name) && src.get(ty.byte_range()) == Some("never")
}

/// The function that `statement`, a call or the `return` or `throw` of one,
/// passes `name` to, once and as it is. `None` when an argument before it may
/// do more than read a value, or the index is unsure.
fn passed_to<'s>(statement: Node, name: &str, src: &'s str) -> Option<Helper<'s>> {
    if !is_value_statement(statement) {
        return None;
    }
    let inner = children(statement);
    let [call] = inner.as_slice() else {
        return None;
    };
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

/// Whether a jump stands before `node` in its block, or before a block around
/// it, up to `function`: code after one is never reached.
fn after_jump(node: Node, function: Node) -> bool {
    let mut child = node;
    while let Some(parent) = child.parent().filter(|_| child != function) {
        if matches!(
            parent.kind(),
            "statement_block" | "switch_case" | "switch_default"
        ) {
            let mut before = children(parent).into_iter();
            let start = child.start_byte();
            if before.any(|n| n.start_byte() < start && is_jump(n)) {
                return true;
            }
        }
        child = parent;
    }
    false
}

/// Whether `function` binds `name` exactly once, in any scope.
fn bound_once(function: Node, name: &str, src: &str) -> bool {
    let mut times = 0usize;
    let mut stack = vec![function];
    while let Some(node) = stack.pop() {
        times += bound_names(node, src)
            .iter()
            .filter(|n| **n == name)
            .count();
        if times > 1 {
            return false;
        }
        stack.extend(children(node));
    }
    times == 1
}

/// Whether an assignment, a `++` or `--`, or a loop in `switch` writes to `name`
/// or to a part of it. An index that only reads it, as in `n[name] = 1`, doesn't.
fn assigned_in(switch: Node, name: &str, src: &str) -> bool {
    let mut stack = vec![switch];
    while let Some(node) = stack.pop() {
        let target = match node.kind() {
            "assignment_expression" | "augmented_assignment_expression" | "for_in_statement" => {
                node.child_by_field_name("left")
            }
            "update_expression" => node.child_by_field_name("argument"),
            _ => None,
        };
        if target.is_some_and(|target| writes_to(target, name, src)) {
            return true;
        }
        stack.extend(children(node));
    }
    false
}

/// Whether an assignment to `target` may write to `name` or to a part of it.
fn writes_to(target: Node, name: &str, src: &str) -> bool {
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

/// The files of the merge, and what was read from those that matter.
struct World<'f, 's> {
    files: &'f [&'f FileAnalysis<'s>],
    /// The merged text of the files no entities were read from.
    opaque: &'f [&'f str],
    /// Each file's versions. `None`: one of them is unknown.
    modules: HashMap<usize, Option<[Module<'s>; 4]>>,
}

/// How sure it is that a possible check of the base is one.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Certainty {
    Sure,
    /// If the code before it excludes every member of the type.
    IfNarrowed,
    Unsure,
}

/// A switch of one version on the type of a [`Candidate`].
struct Resolved<'m, 's> {
    site: &'m Site<'s>,
    missing: Vec<Key<'s>>,
    /// Its `default` is known to be a `never` check in this version.
    checked: bool,
}

impl<'s> World<'_, 's> {
    /// Read every version of `file`, once. A file that is read only for its
    /// functions is not read `whole`, so those come last: a user of one type may
    /// hold the function of another.
    fn read(&mut self, file: usize, whole: bool) {
        if self.modules.contains_key(&file) {
            return;
        }
        let read = |f: &FileAnalysis<'s>, v: usize| {
            let src = f.src[v];
            // A user may call an imported `never` check of any name.
            if src.is_empty() || (!whole && !src.contains("never")) {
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

    /// The members of the type of `c` in version `v`, or the values of
    /// `property` in its arms.
    fn members(
        &self,
        c: &Candidate,
        v: usize,
        property: Option<&str>,
    ) -> Option<Cow<'_, Members<'s>>> {
        let module = self.module(c.home, v)?;
        let decl = module.types.get(c.name)?;
        if module.times_bound(c.name) != 1 {
            return None;
        }
        match property {
            None => decl.members.as_ref().map(Cow::Borrowed),
            Some(p) => property_members(decl.objects.as_ref()?, p).map(Cow::Owned),
        }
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

    /// The files that the switches and doubts of `users` import their functions
    /// from.
    fn imported_helpers(&self, users: &BTreeSet<usize>) -> BTreeSet<usize> {
        let mut out = BTreeSet::new();
        for &file in users {
            for v in [BASE, OURS, THEIRS, MERGED] {
                let Some(module) = self.module(file, v) else {
                    continue;
                };
                let sites = module.sites.iter().filter_map(|site| site.helper);
                let doubts = module.doubts.iter().filter_map(|doubt| doubt.kind.callee());
                for name in sites.map(|(name, _)| name).chain(doubts) {
                    if let Some((source, _)) = module.imports.get(name) {
                        out.extend(self.imported_file(file, v, source));
                    }
                }
            }
        }
        out
    }

    /// The file that declares the function `name` of version `v` of `file`, its
    /// name there, and the function.
    fn function(
        &self,
        file: usize,
        v: usize,
        name: &'s str,
    ) -> Option<(usize, &'s str, &Function)> {
        let module = self.module(file, v)?;
        if module.times_bound(name) != 1 {
            return None;
        }
        if let Some(function) = module.functions.get(name) {
            return Some((file, name, function));
        }
        let (source, original) = module.imports.get(name)?;
        let home = self.imported_file(file, v, source)?;
        let there = self.module(home, v)?;
        let function = there.functions.get(original)?;
        (function.exported && there.times_bound(original) == 1)
            .then_some((home, *original, function))
    }

    /// Whether the parameter of `helper` in version `v` of `file` is known to be
    /// a `never`.
    fn takes_never(&self, file: usize, v: usize, (name, index): Helper<'s>) -> bool {
        self.function(file, v, name)
            .is_some_and(|(_, _, f)| f.never.get(index) == Some(&true))
    }

    /// Whether the function or class `name` in version `v` of `file` may have a
    /// parameter that is a `never`. A global that isn't declared here has none,
    /// unless its name says so.
    fn may_take_never(&self, file: usize, v: usize, name: &'s str) -> bool {
        match self.function(file, v, name) {
            Some((_, _, function)) => function.never.contains(&true),
            None => {
                let bound = |module: &Module| module.times_bound(name) > 0;
                self.module(file, v).map_or(true, bound) || names_never(name)
            }
        }
    }

    /// Whether the function `name` in version `v` of `file` is known to have a
    /// parameter that is a `never`.
    fn has_never(&self, file: usize, v: usize, name: &'s str) -> bool {
        self.function(file, v, name)
            .is_some_and(|(_, _, function)| function.never.contains(&true))
    }

    /// The places in version `v` of `file` with a possible `never` check that
    /// [`Self::sites`] doesn't know as one on the type of `c`, and how
    /// sure it is that it is a check.
    fn doubts(&self, file: usize, v: usize, c: &Candidate) -> Vec<(Place<'s>, Certainty)> {
        let Some(module) = self.module(file, v) else {
            return Vec::new();
        };
        let may = |callee: Option<&'s str>| {
            callee.map_or(true, |name| self.may_take_never(file, v, name))
        };
        let mut out = Vec::new();
        for doubt in &module.doubts {
            let certainty = match doubt.kind {
                DoubtKind::Sure => Certainty::Sure,
                DoubtKind::Passes {
                    callee,
                    likely,
                    narrowed,
                } => {
                    if callee.is_some_and(|name| self.has_never(file, v, name)) {
                        Certainty::Sure
                    } else if !likely || !may(callee) {
                        continue;
                    } else if narrowed {
                        Certainty::IfNarrowed
                    } else {
                        Certainty::Unsure
                    }
                }
            };
            out.push((doubt.place, certainty));
        }
        for site in &module.sites {
            let known = self
                .resolve(file, v, site, c)
                .is_some_and(|site| site.checked);
            if !known && may(site.helper.map(|(name, _)| name)) {
                out.push((site.place, Certainty::IfNarrowed));
            }
        }
        out
    }

    /// Whether the base has the code of `site`, of `file`, in another file: a
    /// side that only moves a switch adds no check.
    fn moved(&self, file: usize, site: &Site) -> bool {
        let text = site.place.part;
        let text = text.strip_prefix("export ").unwrap_or(text);
        let mut others = self.files.iter().enumerate().filter(|(i, _)| *i != file);
        others.any(|(_, f)| f.src[BASE].contains(text))
    }

    /// Whether another file may add an overload to `helper` in the merge.
    fn overloaded_elsewhere(&self, file: usize, (name, _): Helper<'s>) -> bool {
        self.function(file, MERGED, name)
            .map_or(true, |(home, name, _)| {
                declared_elsewhere(self.files, self.opaque, home, name)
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
    fn sites(&self, file: usize, v: usize, c: &Candidate) -> Option<Vec<Resolved<'_, 's>>> {
        let sites = self.module(file, v)?.sites.iter();
        Some(
            sites
                .filter_map(|site| self.resolve(file, v, site, c))
                .collect(),
        )
    }

    /// `site`, of version `v` of `file`, if it is on the type of `c`.
    fn resolve<'m>(
        &self,
        file: usize,
        v: usize,
        site: &'m Site<'s>,
        c: &Candidate,
    ) -> Option<Resolved<'m, 's>> {
        if self.names(file, v, site.ty, c) != Some(true) {
            return None;
        }
        let missing = self.members(c, v, site.property)?.missing(&site.cases)?;
        let checked = site.helper.map_or(true, |h| self.takes_never(file, v, h));
        Some(Resolved {
            site,
            missing,
            checked,
        })
    }

    /// Whether the side of `c` alone added every one of `missing`, members that a
    /// switch on `property` lacks.
    fn added(&self, c: &Candidate, property: Option<&str>, missing: &[Key]) -> bool {
        let (x, y) = (c.side.version(), c.side.other().version());
        let [Some(base), Some(with), Some(without), Some(merged)] =
            [BASE, x, y, MERGED].map(|v| self.members(c, v, property))
        else {
            return false;
        };
        [&base, &with, &without]
            .iter()
            .all(|m| m.is_enum == merged.is_enum)
            && missing
                .iter()
                .all(|m| merged.has(m) && with.has(m) && !base.has(m) && !without.has(m))
    }

    fn report(&self, c: &Candidate, out: &mut Vec<Finding>) {
        for &file in &c.users {
            let [Some(base), Some(ours), Some(theirs), Some(merged)] =
                [BASE, OURS, THEIRS, MERGED].map(|v| self.sites(file, v, c))
            else {
                continue;
            };
            // Broken before the merge.
            let mut inputs = base.iter().chain(&ours).chain(&theirs);
            if inputs.any(|s| s.checked && !s.missing.is_empty()) {
                continue;
            }
            let other = match c.side.other() {
                MergeSide::Ours => &ours,
                MergeSide::Theirs => &theirs,
            };
            // Checks of the base that this one can't read. By text, not by number:
            // a rewritten one and an unrelated new one would even out.
            let doubts = self.doubts(file, BASE, c);
            let kept = match doubts.is_empty() {
                true => Vec::new(),
                false => self.doubts(file, c.side.other().version(), c),
            };
            let kept: HashSet<&str> = kept.iter().map(|(place, _)| place.part).collect();
            if doubts.iter().any(|(place, _)| !kept.contains(place.part)) {
                continue;
            }
            for Resolved { site, missing, .. } in merged.iter().filter(|s| s.checked) {
                // An old switch may call a function that this check can't read,
                // and that takes a `never` all the same: with a call, count it
                // too, so that a side that only moves the function adds nothing.
                let count = |all: &[Resolved], unsure: bool| {
                    let same = |s: &&Resolved| {
                        (s.checked || unsure)
                            && s.site.ty == site.ty
                            && s.site.property == site.property
                            && s.site.cases == site.cases
                    };
                    all.iter().filter(same).count()
                };
                let checked_before = doubts.iter().any(|(place, certainty)| {
                    mentions(place.whole, site.ty)
                        && match certainty {
                            Certainty::Sure => true,
                            Certainty::IfNarrowed => names_all(place.before, &site.cases),
                            Certainty::Unsure => false,
                        }
                });
                if missing.is_empty()
                    || checked_before
                    || site.silenced
                    || !self.added(c, site.property, missing)
                    || count(other, false) <= count(&base, site.helper.is_some())
                    || self.moved(file, site)
                    || site
                        .helper
                        .is_some_and(|helper| self.overloaded_elsewhere(file, helper))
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
                    message: message(c, missing, site),
                });
            }
        }
    }
}

fn message(c: &Candidate, missing: &[Key], site: &Site) -> String {
    let mut to = format!(" to `{}`", c.name);
    let property = site.property.map(|p| format!("{p}: ")).unwrap_or_default();
    let mut names = Vec::new();
    for key in missing {
        names.push(match key {
            Key::Member(m) => {
                to.clear();
                format!("`{}.{m}`", c.name)
            }
            Key::Str(text) => format!("`{property}\"{text}\"`"),
            Key::Num(number) => format!("`{property}{number}`"),
        });
    }
    format!(
        "{} added {}{to}, but {} added a `switch` with a `never` check that lacks {} (line {})",
        c.side.name(),
        names.join(", "),
        c.side.other().name(),
        if missing.len() == 1 { "it" } else { "them" },
        site.line
    )
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    /// The findings, and the most source bytes parsed again at once, with every
    /// syntax tree dropped: 0 means the check read no tree.
    fn run_dropped(files: &[(&str, [&str; 4])]) -> (usize, usize) {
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
        let bytes = reparsed::peak_of(|| run(&files, &[], &mut out));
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

        // The same for a union of object types and a `satisfies`.
        let o = "export type O = { k: 'a' } | { k: 'b' };\n";
        let o2 = "export type O = { k: 'a' } | { k: 'b' } | { k: 'c' };\n";
        let l = "import { O } from './o';\nexport function g(o: O) {\n  switch (o.k) {\n    \
                 case 'a':\n      return 1;\n    case 'b':\n      return 2;\n    default:\n      \
                 o satisfies never;\n  }\n}\n";
        let (found, bytes) = run_dropped(&[("o.ts", [o, o2, o, o2]), ("b.ts", ["", "", l, l])]);
        assert_eq!(found, 1);
        assert!(bytes > 0, "the counter must see a tree that is read");
        for (name, files) in [
            ("no arm added", [("o.ts", [o; 4]), ("b.ts", ["", "", l, l])]),
            (
                "an old satisfies",
                [("o.ts", [o, o2, o, o2]), ("b.ts", [l; 4])],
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
}
