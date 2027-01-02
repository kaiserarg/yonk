//! A call of a method as it was, added by one side while the other changed the
//! method's signature and the calls in the file.
//!
//! ```java
//! void second() { make(2, "b"); }           // ours adds it, and
//! int make(int n, String name) { ... }      // ours: was make(int n)
//! void third() { make(3); }                 // theirs adds it
//! ```
//!
//! The call and the definition are in different entities, so the entity merge
//! sees nothing wrong. Git conflicts when the edits touch, and then so does this.
//! [`renamed_member`](super) asks here when it finds no outdated name.
//!
//! # The rule
//!
//! One side changed the signatures that a name has in this file, the other
//! didn't, and the merge has the new ones. A call that the other side has and
//! the changer doesn't is a conflict where git has one too, when either
//!
//! - no definition in the merge takes its number of arguments, or the type
//!   arguments it names, and one did before. The changer itself has no such
//!   call: one it left alone shows that the name is also something else's. A
//!   call on another value (`x.make(3)`) may be of another type's method, and
//!   JavaScript lets a call leave arguments out, so there base needs a call
//!   like it, which the changer then changed; or
//! - the changer rewrote every call in base, and the name has one signature in
//!   each version. This is for what the count doesn't tell: `make(int)` to
//!   `make(String)`, or `Make()` to `Make<T>()`, whose `T` the compiler can't
//!   always find. Parameters only added to the end, or taken from it, are left
//!   to the first rule.
//!
//! # Speed
//!
//! Reading all signatures and calls takes a fifth of a merge or more. So only
//! the definitions in the parts of the trees that differ are read first
//! ([`edited`]): in most merges no signature changed, and nothing else is done.
//! Of the names whose signatures may have changed only those called on the
//! lines in git's conflicts count, and only the parts of the trees with such a
//! name in them are read for calls. The merge is parsed when it may still have
//! a call the old way.
//!
//! # What it doesn't see
//!
//! The same mistake where git is clean (`yonk check` looks there), a method
//! that another file defines, another return type, a file that conflicts
//! elsewhere, and calls with spread arguments.

use super::{conflicts_around, Found};
use crate::checks::arity::{go_param_list, js_param_list, py_param_list, Param, ParamRole};
use crate::checks::csharp;
use crate::line;
use crate::parse::{named_children, parse_with_tree, Parsed};
use crate::Language;
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

mod edited;
#[cfg(test)]
mod tests;

/// What a name is called as. Java and C# have no free functions.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Role {
    Function,
    Method,
    Constructor,
}

type Key<'a> = (Role, &'a str);

#[derive(Clone, PartialEq, Eq, Hash)]
struct Signature {
    type_params: usize,
    /// The types of the parameters, as far as the language writes them.
    types: Vec<String>,
    /// How many arguments it takes, at least and at most; `None` if unknown.
    counts: Option<(usize, Option<usize>)>,
}

impl Signature {
    fn takes(&self, call: &Call) -> bool {
        let (Some((min, max)), Some(n)) = (self.counts, call.args) else {
            return true;
        };
        let named = call.type_args == 0 || call.type_args == self.type_params;
        named && n >= min && max.map_or(true, |max| n <= max)
    }

    /// Whether the only difference to `other` is parameters at the end.
    fn extends(&self, other: &Self) -> bool {
        self.type_params == other.type_params
            && (self.types.starts_with(&other.types) || other.types.starts_with(&self.types))
    }
}

struct Call {
    /// `make(1)` or `this.make(1)`, which can only be of this file's `make`
    /// or an inherited one.
    own: bool,
    type_args: usize,
    /// `None` when a spread argument hides the number.
    args: Option<usize>,
    /// The type arguments and the arguments, without white space.
    text: String,
    line: usize,
    at: usize,
}

#[derive(Default)]
struct Names<'a> {
    defined: HashMap<Key<'a>, HashSet<Signature>>,
    calls: HashMap<Key<'a>, Vec<Call>>,
}

/// The clean merge `merged` of `texts` (`[base, ours, theirs]`) with a conflict
/// around the calls in the old way; `None` when there are none. `git` gives
/// both resolutions of git's conflicts, or `None` when git is clean.
pub(super) fn check<'g>(
    lang: Language,
    texts: [&str; 3],
    parses: [&Parsed; 3],
    merged: &str,
    opts: &line::MergeOptions,
    git: impl FnOnce() -> Option<&'g [String; 2]>,
) -> Option<Found> {
    // Most merges stop here, after a look at what the sides changed.
    let edited = edited::names(lang, parses.map(|p| p.tree.root_node()), texts);
    if edited.is_empty() {
        return None;
    }
    let git = git()?;
    let mut called = contested_calls(merged, git);
    called.retain(|name| edited.contains(name));
    if called.is_empty() {
        return None;
    }
    let names = |i: usize| Names::of(lang, parses[i].tree.root_node(), texts[i], &called);
    let base = names(0);
    if base.defined.is_empty() {
        return None;
    }
    let [ours, theirs] = [1, 2].map(names);
    let mut changed: [Vec<Key>; 2] = Default::default();
    for (key, was) in &base.defined {
        let same = [&ours, &theirs].map(|side| side.defined.get(key) == Some(was));
        match same {
            [false, true] if ours.defined.contains_key(key) => changed[0].push(*key),
            [true, false] if theirs.defined.contains_key(key) => changed[1].push(*key),
            _ => {}
        }
    }
    let sides = [(&ours, &theirs), (&theirs, &ours)];
    let mut doubts: [Vec<Doubt>; 2] = Default::default();
    for (i, (changer, caller)) in sides.into_iter().enumerate() {
        let keys = changed[i].iter();
        doubts[i].extend(keys.filter_map(|key| Doubt::of(lang, *key, &base, changer, caller)));
    }
    if doubts.iter().all(Vec::is_empty) {
        return None;
    }
    let tree = parse_with_tree(lang, merged).ok()?;
    let after = Names::of(lang, tree.tree.root_node(), merged, &called);
    let uses = doubts.map(|doubts| {
        let real = doubts
            .iter()
            .filter(|d| after.defined.get(&d.key) == Some(d.is));
        let calls = real.flat_map(|d| after.calls_of(&d.key).iter().filter(|c| d.hits(c)));
        calls.map(|c| (c.line, c.at)).collect::<Vec<_>>()
    });
    if uses.iter().all(Vec::is_empty) {
        return None;
    }
    conflicts_around(texts, merged, &tree, opts, git, uses)
}

/// A name whose signatures one side changed, and the calls that the other side
/// may have added the old way.
struct Doubt<'a> {
    key: Key<'a>,
    was: &'a HashSet<Signature>,
    is: &'a HashSet<Signature>,
    /// The texts of those calls.
    new: HashSet<&'a str>,
    /// The changer rewrote every call in base.
    rewritten: bool,
    /// The number of arguments can't tell, as the changer has a call of its
    /// own that doesn't fit.
    strays: bool,
    /// Every call counts, not only those of this file's own methods.
    any: bool,
    /// No call counts on its own: the language lets it leave arguments out.
    loose: bool,
}

impl<'a> Doubt<'a> {
    /// `None` when no call can be in the old way, whatever the merge has.
    fn of(
        lang: Language,
        key: Key<'a>,
        base: &'a Names<'a>,
        changer: &'a Names<'a>,
        caller: &'a Names<'a>,
    ) -> Option<Self> {
        let (was, is) = (base.defined.get(&key)?, changer.defined.get(&key)?);
        let [before, now] = [base, changer].map(|v| v.calls_of(&key));
        let strays = now.iter().any(|c| !takes(is, c));
        let mut doubt = Self {
            key,
            was,
            is,
            // The changer's own calls are not in doubt.
            new: added(caller, changer, &key),
            rewritten: rewrote(was, is, before, now),
            strays,
            any: !strays && before.iter().any(|c| !takes(is, c)),
            loose: lang.name() == "javascript",
        };
        let hits = caller.calls_of(&key).iter().filter(|c| doubt.hits(c));
        doubt.new = texts_of(hits).collect();
        (!doubt.new.is_empty()).then_some(doubt)
    }

    /// Whether `call` is a new one the old way.
    fn hits(&self, call: &Call) -> bool {
        let counts = !self.strays && (self.any || call.own && !self.loose);
        let misfit = counts && !takes(self.is, call) && takes(self.was, call);
        self.new.contains(call.text.as_str()) && (self.rewritten || misfit)
    }
}

fn takes(signatures: &HashSet<Signature>, call: &Call) -> bool {
    signatures.iter().any(|s| s.takes(call))
}

/// The names that may be called on the lines of `merged` that git didn't settle,
/// going by the text alone.
fn contested_calls<'a>(merged: &'a str, git: &[String; 2]) -> HashSet<&'a str> {
    let picks = git.each_ref().map(|pick| {
        let mut rows: HashMap<&str, usize> = HashMap::new();
        for row in pick.split_inclusive('\n') {
            *rows.entry(row).or_default() += 1;
        }
        rows
    });
    let mut all: HashMap<&str, usize> = HashMap::new();
    for row in merged.split_inclusive('\n') {
        *all.entry(row).or_default() += 1;
    }
    let mut out = HashSet::new();
    let mut at = 0;
    for row in merged.split_inclusive('\n') {
        let start = at;
        at += row.len();
        let fewer = |pick: &HashMap<&str, usize>| pick.get(row) < all.get(row);
        if !picks.iter().any(fewer) {
            continue;
        }
        let mut from = start;
        for word in row.split(|c| !in_name(c)) {
            let end = from + word.len();
            let member = merged[..from].ends_with(['.', ':']);
            from = end + merged[end..].chars().next().map_or(0, char::len_utf8);
            // No language here has a function with such a name, but a method.
            let keyword = matches!(word, "if" | "for" | "return" | "else") && !member;
            // The arguments, type arguments or a comment, maybe on the next line.
            let open = ['(', '<', '[', ':', '?', '!', '`', '/', '\\', '#'];
            if !word.is_empty() && !keyword && merged[end..].trim_start().starts_with(open) {
                out.insert(word);
            }
        }
    }
    out
}

/// A character of a name. Too many are fine, as long as none is an operator.
fn in_name(c: char) -> bool {
    super::in_word(c) || !c.is_ascii() && !c.is_whitespace()
}

/// The calls of `key` that `caller` has and `changer` doesn't.
fn added<'c>(caller: &'c Names, changer: &'c Names, key: &Key<'c>) -> HashSet<&'c str> {
    let known: HashSet<&str> = texts_of(changer.calls_of(key)).collect();
    let calls = texts_of(caller.calls_of(key));
    calls.filter(|text| !known.contains(text)).collect()
}

fn texts_of<'c>(calls: impl IntoIterator<Item = &'c Call>) -> impl Iterator<Item = &'c str> {
    calls.into_iter().map(|c| c.text.as_str())
}

/// Whether a side that changed the signature from `was` to `is` changed each
/// of the calls `before` too, in a way that the number of arguments may not
/// tell.
fn rewrote(
    was: &HashSet<Signature>,
    is: &HashSet<Signature>,
    before: &[Call],
    now: &[Call],
) -> bool {
    let (1, 1, Some(a), Some(b)) = (was.len(), is.len(), was.iter().next(), is.iter().next())
    else {
        return false;
    };
    let now: HashSet<&str> = texts_of(now).collect();
    !a.extends(b)
        && !before.is_empty()
        && !now.is_empty()
        && texts_of(before).all(|text| !now.contains(text))
}

impl<'a> Names<'a> {
    /// The definitions and the calls of the names `wanted` in a file.
    fn of(lang: Language, root: Node, src: &'a str, wanted: &HashSet<&str>) -> Self {
        let mut places = Vec::new();
        let mut from = 0;
        for word in src.split(|c| !in_name(c)) {
            // These two are of a class that has the name.
            if wanted.contains(word) || matches!(word, "constructor" | "__init__") {
                places.push(from);
            }
            from += word.len();
            from += src[from..].chars().next().map_or(0, char::len_utf8);
        }
        // C# can write `@name` for a name that is a keyword.
        let wanted = |(_, name): &Key| wanted.contains(name.trim_start_matches('@'));
        let mut out = Self::default();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            let next = places.partition_point(|at| *at < node.start_byte());
            if places.get(next).map_or(true, |at| *at >= node.end_byte()) {
                continue;
            }
            #[cfg(test)]
            tests::count();
            if let Some((key, signature)) = definition(lang, node, src) {
                if wanted(&key) {
                    out.defined.entry(key).or_default().insert(signature);
                }
            } else if let Some((key, call)) = call(lang, node, src) {
                if wanted(&key) {
                    out.calls.entry(key).or_default().push(call);
                }
            }
            stack.extend(named_children(node));
        }
        out
    }

    fn calls_of<'b>(&'b self, key: &Key<'b>) -> &'b [Call] {
        self.calls.get(key).map_or(&[], Vec::as_slice)
    }
}

fn text<'a>(node: Node, src: &'a str) -> &'a str {
    src.get(node.byte_range()).unwrap_or("")
}

fn squeezed(node: Option<Node>, src: &str) -> String {
    node.map_or("", |n| text(n, src))
        .split_whitespace()
        .collect()
}

/// The children that count: no comments.
fn items(list: Node) -> impl Iterator<Item = Node> {
    let comment = |n: &Node| n.kind().contains("comment");
    named_children(list)
        .into_iter()
        .filter(move |n| !comment(n))
}

fn is_ecma(lang: Language) -> bool {
    matches!(lang.name(), "javascript" | "typescript" | "tsx")
}

/// The name of the class that `node` is in, unless a Python function is
/// between them.
fn owner<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    let mut at = node.parent();
    while let Some(n) = at {
        match n.kind() {
            "class_declaration" | "class" | "abstract_class_declaration" | "class_definition" => {
                return n.child_by_field_name("name").map(|n| text(n, src));
            }
            "function_definition" => return None,
            _ => at = n.parent(),
        }
    }
    None
}

fn definition<'a>(lang: Language, node: Node, src: &'a str) -> Option<(Key<'a>, Signature)> {
    let field = |name| node.child_by_field_name(name);
    let kind = node.kind();
    let name = text(field("name")?, src);
    let type_params = || field("type_parameters").map_or(0, |list| items(list).count());
    let found = match lang.name() {
        "java" => {
            let role = match kind {
                "method_declaration" => Role::Method,
                "constructor_declaration" => Role::Constructor,
                _ => return None,
            };
            ((role, name), java(field("parameters")?, type_params(), src))
        }
        "csharp" => {
            let (role, type_params) = match kind {
                "method_declaration" | "local_function_statement" => {
                    (Role::Method, csharp::type_param_count(node))
                }
                "constructor_declaration" => (Role::Constructor, 0),
                _ => return None,
            };
            let (types, counts) = csharp::read_params(field("parameters")?, src);
            // `x.F()` passes the first argument of an extension method.
            let extension = types.first().is_some_and(|t| t.starts_with("this "));
            let counts = (!extension).then_some((counts.min, counts.max));
            let signature = Signature {
                type_params,
                types,
                counts,
            };
            ((role, name), signature)
        }
        "python" => {
            if kind != "function_definition" {
                return None;
            }
            python(node, name, src)?
        }
        "go" => {
            let role = match kind {
                "function_declaration" => Role::Function,
                "method_declaration" => Role::Method,
                _ => return None,
            };
            let params = go_param_list(field("parameters")?);
            ((role, name), signature(&params, type_params(), src))
        }
        "rust" => {
            if !matches!(kind, "function_item" | "function_signature_item") {
                return None;
            }
            rust(node, name, src)?
        }
        _ if is_ecma(lang) => {
            let (role, name, function) = match kind {
                "function_declaration"
                | "generator_function_declaration"
                | "function_signature" => (Role::Function, name, node),
                "method_definition" | "method_signature" | "abstract_method_signature" => {
                    match name {
                        "constructor" => (Role::Constructor, owner(node, src)?, node),
                        _ => (Role::Method, name, node),
                    }
                }
                "variable_declarator" => {
                    let value = field("value")?;
                    if !matches!(value.kind(), "arrow_function" | "function_expression") {
                        return None;
                    }
                    (Role::Function, name, value)
                }
                _ => return None,
            };
            // `x => ...` has one parameter and no list.
            let type_params = function
                .child_by_field_name("type_parameters")
                .map_or(0, |list| items(list).count());
            let signature = match function.child_by_field_name("parameters") {
                Some(list) => signature(&js_param_list(list, src), type_params, src),
                None => Signature {
                    type_params,
                    types: vec![String::new()],
                    counts: Some((1, Some(1))),
                },
            };
            ((role, name), signature)
        }
        _ => return None,
    };
    Some(found)
}

/// The signature with the parameters `params`, as the arity check reads them.
fn signature(params: &[Param], type_params: usize, src: &str) -> Signature {
    let mut counts = Some((0, Some(0)));
    let mut types = Vec::new();
    for p in params {
        // Least and most arguments that it takes.
        let (least, most) = match p.role {
            ParamRole::Required => (1, Some(1)),
            // Python's reader doesn't tell whether these have a default.
            ParamRole::Optional | ParamRole::KeywordOnly => (0, Some(1)),
            ParamRole::Variadic | ParamRole::KeywordSplat => (0, None),
            ParamRole::Separator | ParamRole::NotArgument => continue,
            ParamRole::Unknown => {
                counts = None;
                continue;
            }
        };
        counts = counts.map(|(min, max): (usize, Option<usize>)| {
            let max = max.zip(most).map(|(a, b)| a + b);
            (min + least, max)
        });
        types.push(squeezed(p.node.child_by_field_name("type"), src));
    }
    Signature {
        type_params,
        types,
        counts,
    }
}

fn java(params: Node, type_params: usize, src: &str) -> Signature {
    let (mut min, mut more, mut known) = (0, false, true);
    let mut types = Vec::new();
    for p in items(params) {
        match p.kind() {
            "formal_parameter" => {
                min += 1;
                types.push(squeezed(p.child_by_field_name("type"), src));
            }
            "spread_parameter" => {
                more = true;
                types.push(squeezed(Some(p), src));
            }
            "receiver_parameter" => {}
            _ => known = false,
        }
    }
    Signature {
        type_params,
        types,
        counts: known.then_some((min, (!more).then_some(min))),
    }
}

fn python<'a>(node: Node, name: &'a str, src: &'a str) -> Option<(Key<'a>, Signature)> {
    let params = py_param_list(node.child_by_field_name("parameters")?);
    let decorators: Vec<&str> = node
        .parent()
        .filter(|p| p.kind() == "decorated_definition")
        .map(|p| items(p).filter(|n| n.kind() == "decorator"))
        .into_iter()
        .flatten()
        .map(|n| text(n, src).trim_start_matches('@').trim())
        .collect();
    let class = owner(node, src);
    let bound = class.is_some() && !decorators.contains(&"staticmethod");
    let own = usize::from(
        bound
            && params
                .first()
                .is_some_and(|p| p.role == ParamRole::Required),
    );
    let mut signature = signature(&params[own..], 0, src);
    let keeps = ["staticmethod", "classmethod", "abstractmethod", "override"];
    if decorators.iter().any(|d| !keeps.contains(d)) {
        // It may give the function other parameters.
        signature.counts = None;
    }
    let key = match class {
        Some(class) if name == "__init__" => (Role::Function, class),
        Some(_) => (Role::Method, name),
        None => (Role::Function, name),
    };
    Some((key, signature))
}

fn rust<'a>(node: Node, name: &'a str, src: &'a str) -> Option<(Key<'a>, Signature)> {
    let mut role = Role::Function;
    let mut types = Vec::new();
    for p in items(node.child_by_field_name("parameters")?) {
        match p.kind() {
            "self_parameter" => role = Role::Method,
            "parameter" => types.push(squeezed(p.child_by_field_name("type"), src)),
            _ => {}
        }
    }
    let counts = Some((types.len(), Some(types.len())));
    let type_params = node
        .child_by_field_name("type_parameters")
        .map_or(0, |list| {
            items(list)
                .filter(|p| !p.kind().contains("lifetime"))
                .count()
        });
    let signature = Signature {
        type_params,
        types,
        counts,
    };
    Some(((role, name), signature))
}

fn call<'a>(lang: Language, node: Node, src: &'a str) -> Option<(Key<'a>, Call)> {
    let constructor = match node.kind() {
        "object_creation_expression" | "new_expression" => true,
        "method_invocation" | "invocation_expression" | "call_expression" | "call" => false,
        _ => return None,
    };
    let arguments = node.child_by_field_name("arguments")?;
    let mut type_args = node.child_by_field_name("type_arguments");
    let (name, receiver) = if constructor {
        let of = node
            .child_by_field_name("type")
            .or_else(|| node.child_by_field_name("constructor"))?;
        // `new T<int>()` names the type's arguments, not the constructor's.
        type_args = None;
        let name = match of.kind() {
            "generic_type" | "generic_name" => of.named_child(0)?,
            _ => of,
        };
        (name, None)
    } else if node.kind() == "method_invocation" {
        let object = node.child_by_field_name("object");
        (
            node.child_by_field_name("name")?,
            object.map(|n| text(n, src)),
        )
    } else {
        let mut of = node.child_by_field_name("function")?;
        if of.kind() == "generic_function" {
            type_args = of.child_by_field_name("type_arguments");
            of = of.child_by_field_name("function")?;
        }
        let part = |names: &[&str]| names.iter().find_map(|n| of.child_by_field_name(n));
        let (mut name, receiver) = match of.kind() {
            "identifier" | "generic_name" => (of, None),
            _ => {
                let on = part(&["expression", "object", "operand", "value", "path"]);
                let name = part(&["name", "property", "field", "attribute"])?;
                // C#'s `a?.F()` has its `a` further out.
                (name, Some(on.map_or("", |n| text(n, src))))
            }
        };
        if name.kind() == "generic_name" {
            type_args = items(name).find(|n| n.kind() == "type_argument_list");
            name = name.named_child(0)?;
        }
        (name, receiver)
    };
    // Of the class above, which another file may have.
    if receiver.is_some_and(|r| matches!(r, "super" | "base" | "super()")) {
        return None;
    }
    let scoped = node
        .child_by_field_name("function")
        .is_some_and(|f| f.kind() == "scoped_identifier");
    let role = match receiver {
        _ if constructor => Role::Constructor,
        _ if matches!(lang.name(), "java" | "csharp") => Role::Method,
        // Rust's `T::new()`. A method called so has one argument more.
        Some(_) if !scoped => Role::Method,
        _ => Role::Function,
    };
    let own = receiver.map_or(true, |r| matches!(r, "this" | "self" | "cls" | "Self"));
    let mut given = 0;
    let mut spread = arguments.kind() == "template_string";
    for arg in items(arguments) {
        given += 1;
        spread |= matches!(
            arg.kind(),
            "spread_element" | "list_splat" | "dictionary_splat" | "variadic_argument"
        );
        // Go passes on all the results of `f(g())`.
        spread |= lang.name() == "go" && arg.kind() == "call_expression";
    }
    let call = Call {
        own,
        type_args: type_args.map_or(0, |list| items(list).count()),
        args: (!spread).then_some(given),
        text: squeezed(type_args, src) + &squeezed(Some(arguments), src),
        line: name.start_position().row,
        at: name.start_byte(),
    };
    Some(((role, text(name, src)), call))
}
