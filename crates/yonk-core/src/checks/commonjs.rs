//! A `require` of a name the other side dropped from `module.exports` (beads
//! yonk-k7p9r, yonk-1lp83.179 and yonk-1lp83.298). Git merges this clean, and
//! the name is `undefined` at run time.
//!
//! A finding here can make the merge driver refuse a clean merge, so every
//! doubt means no finding:
//!
//! - The module exports with one top-level `module.exports = { .. }` with plain
//!   keys, which top-level `module.exports.h = ..` lines may follow, or with
//!   top-level `exports.h = ..` and `module.exports.h = ..` lines only, and
//!   nothing else in it mentions `exports` ([`exports`]).
//! - The other side added `const { h } = require("./a")` or `require("./a").h`
//!   where a missing name matters: no default, no test of the name, no `try`
//!   and no mock ([`Target::uses`]).
//! - Or it added `a.h(..)`, `new a.h(..)` or `a.h.x` after
//!   `const a = require("./a")`, and the file does nothing with `a` but read
//!   its members, and nothing with `a.h` that a missing name would survive
//!   ([`Binding::see`]). All reads through one `a` are one use.
//! - The path is relative and names one file of the merge.
//! - No merged file assigns to a member of that name.
//!
//! `./a` names `a.js` before `a/index.js`, and `a/package.json` can name another
//! main file. When a finding rests on an index file, the repository is asked
//! once for the unchanged files that would win over it ([`Use::winners`]); if
//! one does, or that can't be told, there is no finding (bead
//! yonk-1lp83.65). When the definition is gone too, `broken_references` has
//! reported the use already, and that finding goes only on proof that every
//! mention of the name in the file is of an unchanged `a.js`
//! ([`Candidate::all_from`]).
//!
//! Limits: not seen are a module that has an `exports.h = ..` line beside
//! `module.exports = { .. }`, or a `module.exports.h = ..` line before it, or
//! that writes `exports = module.exports = { .. }`, `exports["h"] = ..` or
//! `module.exports["h"] = ..`, and, after `const a = require("./a")`, a
//! `const { h } = a`, an `a.h` that is only read as a value, an `a` that is
//! passed on and an `a` that the file binds twice. An
//! `exports.h = ..` in any other merged file counts as an assignment to the
//! name. [`super::check_merge`] has no repository to ask and still takes
//! the path for the index file. A `package.json` that the merge changed is not
//! judged reliably: the repository leaves it out, so it counts as missing.
//!
//! What was dropped is guessed from the texts first, so a merge without such a
//! change walks no tree and parses nothing again.

use super::keys_ecma::resolves_to;
use super::moved_import_ecma::{before_index, read_standing};
use super::{
    mentions, node_field, plain_string, unwrapped, uses_ts, walk, FileAnalysis, Finding,
    FindingKind, MergeSide, RepoFiles, BASE, MERGED,
};
use crate::Language;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// Names every object has without exporting them.
const INHERITED: [&str; 8] = [
    "constructor",
    "toString",
    "toLocaleString",
    "valueOf",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "__proto__",
];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let mut found = Vec::new();
    for (home, f) in files.iter().enumerate() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let names = candidates(files, home, side, opaque);
            if names.is_empty() {
                continue;
            }
            for name in dropped(f, side, names).unwrap_or_default() {
                let target = Target { files, home, name };
                found.extend(target.check(side).unwrap_or_default());
            }
        }
    }
    // The definition may be gone as well: `broken_references` said so.
    let (reported, mut found): (Vec<_>, Vec<_>) =
        found.into_iter().partition(|c| c.is_reported(out));
    let Some(repo) = repo else {
        report(&found, out);
        return;
    };
    // Each with the one file that can refute what is reported.
    let refutable: Vec<(Candidate, String)> = reported
        .into_iter()
        .filter(|c| out.iter().any(|o| c.is_deletion(o)))
        .filter_map(|c| {
            let beside = c.all_from()?;
            Some((c, beside))
        })
        .collect();
    let mut wanted: BTreeSet<String> = refutable.iter().map(|(_, path)| path.clone()).collect();
    for c in &found {
        for one in &c.uses {
            wanted.extend(one.winners(c.user.path, c.home));
            wanted.extend(one.manifest(c.user.path, c.home));
        }
    }
    let standing = read_standing(files, repo, wanted);
    for (candidate, beside) in refutable {
        let text = standing.get(&beside).and_then(Option::as_deref);
        if text.is_some_and(|t| mentions(t, candidate.name) && !may_forward(t)) {
            out.retain(|o| !candidate.is_deletion(o));
        }
    }
    for c in &mut found {
        let (user, home) = (c.user.path, c.home);
        c.uses.retain(|one| {
            let other_main = one.manifest(user, home).is_some_and(|path| {
                standing
                    .get(&path)
                    .is_some_and(|text| names_other_main(text.as_deref()))
            });
            let mut winners = one.winners(user, home).into_iter();
            !other_main && !winners.any(|path| standing.contains_key(&path))
        });
    }
    report(&found, out);
}

/// Add a finding for each candidate that still has a use.
fn report(found: &[Candidate], out: &mut Vec<Finding>) {
    for candidate in found {
        // Again: two modules may have dropped the same name.
        if !candidate.is_reported(out) {
            out.extend(candidate.finding());
        }
    }
}

/// Whether a module with this text may pass on what another file of the
/// repository exports.
fn may_forward(text: &str) -> bool {
    [
        "./",
        "'.'",
        "\".\"",
        "`.`",
        "'..'",
        "\"..\"",
        "`..`",
        "__dirname",
        "__filename",
    ]
    .iter()
    .any(|part| text.contains(part))
}

/// Whether a `package.json` with this text may name another main file than
/// `index.js`. `None` is one that can't be read.
fn names_other_main(text: Option<&str>) -> bool {
    let manifest = text.and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok());
    let Some(manifest) = manifest else {
        return true;
    };
    let main = manifest.get("main").and_then(|main| main.as_str());
    main.is_some_and(|main| {
        let main = main.strip_prefix("./").unwrap_or(main);
        !matches!(main, "" | "." | "index" | "index.js")
    })
}

/// The names `side` may have dropped from the exports of `files[home]` while
/// the other side added a `require` of them, judged by the texts alone.
fn candidates<'a>(
    files: &[FileAnalysis<'a>],
    home: usize,
    side: MergeSide,
    opaque: &[&str],
) -> BTreeSet<&'a str> {
    let (x, y) = (side.version(), side.other().version());
    let none = BTreeSet::new();
    let Some(f) = files.get(home) else {
        return none;
    };
    if f.lang != Language::JavaScript || f.src[x] == f.src[BASE] || !(0..4).all(|v| f.tree_ok(v)) {
        return none;
    }
    let keys = |v: usize| export_slice(f.src[v]).unwrap_or_default();
    let mut gone = member_names(f.src[BASE]);
    if !gone.is_empty() {
        let left = member_names(f.src[x]);
        gone.retain(|name| !left.contains(name));
    }
    if keys(BASE) != keys(x) {
        // Counts, not sets: `{ h, g: h }` still says `h` as `{ g: h }`.
        let after = words(keys(x));
        let fewer = words(keys(BASE))
            .into_iter()
            .filter(|(name, count)| after.get(name).copied().unwrap_or(0) < *count);
        gone.extend(fewer.map(|(name, _)| name));
    }
    let may_use = |name: &str| {
        files.iter().enumerate().any(|(i, g)| {
            i != home
                && uses_ts(g.lang)
                && g.src[y] != g.src[BASE]
                && [y, MERGED]
                    .iter()
                    .all(|&v| mentions(g.src[v], "require") && mentions(g.src[v], name))
        })
    };
    gone.into_iter()
        .filter(|name| {
            !INHERITED.contains(name)
                && may_use(name)
                && !opaque.iter().any(|text| mentions(text, name))
        })
        .collect()
}

/// The names that `text` seems to assign as `exports.name = ..`. Like
/// [`export_slice`], this only decides whether to look at the tree.
fn member_names(text: &str) -> HashSet<&str> {
    text.split("exports.")
        .skip(1)
        .filter_map(|rest| {
            let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))?;
            let (name, rest) = rest.split_at_checked(end)?;
            let value = rest.trim_start().strip_prefix('=')?;
            (!name.is_empty() && !value.starts_with(['=', '>'])).then_some(name)
        })
        .collect()
}

/// The text of the first object literal assigned to `module.exports`, up to
/// the matching brace. Braces in strings and comments count too: this only
/// decides whether to look at the tree.
fn export_slice(src: &str) -> Option<&str> {
    let object = src.match_indices("module.exports").find_map(|(i, found)| {
        let value = src.get(i + found.len()..)?.trim_start().strip_prefix('=')?;
        Some(value.trim_start()).filter(|v| v.starts_with('{'))
    })?;
    let mut depth = 0usize;
    for (i, c) in object.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        if depth == 0 {
            return object.get(..i);
        }
    }
    None
}

/// How often `text` has each word that can be an identifier.
fn words(text: &str) -> HashMap<&str, usize> {
    let mut out = HashMap::new();
    for word in text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')) {
        if !word.is_empty() && !word.starts_with(|c: char| c.is_ascii_digit()) {
            *out.entry(word).or_insert(0) += 1;
        }
    }
    out
}

/// Those of `names` that `side` surely dropped from the exports of `f`, and
/// that the merge lacks too; `None` if some version's exports are unknown.
fn dropped<'a>(
    f: &FileAnalysis<'a>,
    side: MergeSide,
    mut names: BTreeSet<&'a str>,
) -> Option<BTreeSet<&'a str>> {
    for (v, exported) in [
        (BASE, true),
        (side.version(), false),
        (MERGED, false),
        (side.other().version(), true),
    ] {
        let keys = exports(&*f.tree(v)?, f.src[v])?;
        names.retain(|name| keys.contains(name) == exported);
        if names.is_empty() {
            break;
        }
    }
    Some(names)
}

/// The names a CommonJS module exports. `None` unless each mention of `exports`
/// is in the one top-level `module.exports = { .. }`, with plain keys only, or in
/// a top-level `module.exports.x = ..` after it, or, without such an object,
/// each is in a top-level `exports.x = ..` or `module.exports.x = ..`.
fn exports<'a>(tree: &Tree, src: &'a str) -> Option<HashSet<&'a str>> {
    if src.trim().is_empty() {
        return None; // The file is gone.
    }
    let root = tree.root_node();
    let mut object = None;
    let mut members = HashSet::new();
    // The `module` and `exports` of the assignments that are understood.
    let mut own = HashSet::new();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        let assignment = (statement.kind() == "expression_statement")
            .then(|| statement.named_child(0))
            .flatten()
            .filter(|n| n.kind() == "assignment_expression");
        let Some(assignment) = assignment else {
            continue;
        };
        let left = assignment.child_by_field_name("left")?;
        let right = assignment.child_by_field_name("right")?;
        if let Some(tokens) = module_exports(left, src) {
            // The object also discards what earlier lines exported.
            if right.kind() != "object" || !members.is_empty() || object.replace(right).is_some() {
                return None;
            }
            own.extend(tokens);
        } else if left.kind() == "member_expression" {
            let target = left.child_by_field_name("object")?;
            let name = left
                .child_by_field_name("property")
                .filter(|n| n.kind() == "property_identifier")
                .and_then(|n| src.get(n.byte_range()))
                .filter(|n| !n.contains('\\') && *n != "__proto__");
            let Some(name) = name else {
                continue;
            };
            if let Some(tokens) = module_exports(target, src) {
                own.extend(tokens);
            } else if target.kind() == "identifier"
                && src.get(target.byte_range()) == Some("exports")
            {
                if object.is_some() {
                    return None; // It writes to the object that was replaced.
                }
                own.insert(target.id());
            } else {
                continue;
            }
            members.insert(name);
        }
    }

    let mut known = true;
    walk(tree, |node| {
        let text = match node.kind() {
            "export_statement" => {
                known = false;
                return;
            }
            // `this` is `exports` too, until `module.exports` is replaced.
            "this" => {
                known &= object.is_some() || in_function(node);
                return;
            }
            "identifier"
            | "property_identifier"
            | "shorthand_property_identifier"
            | "shorthand_property_identifier_pattern" => src.get(node.byte_range()),
            _ => return,
        };
        known &= match text {
            Some("exports") => own.contains(&node.id()),
            Some("module") if node.kind() != "property_identifier" => {
                own.contains(&node.id())
                    // `require.main === module`
                    || node.parent().is_some_and(|p| p.kind() == "binary_expression")
            }
            // Node calls the module as a function with `exports` as the first.
            Some("arguments") if is_name(node) => object.is_some() || in_function(node),
            _ => true,
        };
    });
    if !known {
        return None;
    }
    let Some(object) = object else {
        return Some(members);
    };

    let mut keys = members;
    let mut c = object.walk();
    for entry in object.named_children(&mut c) {
        let key = match entry.kind() {
            "comment" => continue,
            "shorthand_property_identifier" => src.get(entry.byte_range()),
            "pair" => key_name(entry.child_by_field_name("key")?, src),
            "method_definition" => key_name(entry.child_by_field_name("name")?, src),
            _ => None,
        };
        keys.insert(key.filter(|k| !k.contains('\\') && *k != "__proto__")?);
    }
    Some(keys)
}

/// The ids of `module` and `exports` if `node` is `module.exports`.
fn module_exports(node: Node, src: &str) -> Option<[usize; 2]> {
    let object = node.child_by_field_name("object")?;
    let property = node.child_by_field_name("property")?;
    (node.kind() == "member_expression"
        && src.get(object.byte_range()) == Some("module")
        && src.get(property.byte_range()) == Some("exports"))
    .then(|| [object.id(), property.id()])
}

/// Whether `node` is in something with a `this` of its own.
fn in_function(node: Node) -> bool {
    std::iter::successors(node.parent(), |n| n.parent()).any(|n| {
        matches!(
            n.kind(),
            "function_declaration"
                | "function_expression"
                | "generator_function"
                | "generator_function_declaration"
                | "method_definition"
                | "class_body"
        )
    })
}

/// The name of a key written as an identifier or a string without escapes.
fn key_name<'a>(key: Node, src: &'a str) -> Option<&'a str> {
    match key.kind() {
        "property_identifier" => src.get(key.byte_range()),
        _ => plain_string(key, src),
    }
}

/// How a file takes the name from the module.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Form<'a> {
    /// `const { h } = require("./a")`
    Pattern,
    /// `require("./a").h`
    Member,
    /// `const a = require("./a")` and then `a.h`, with the local name.
    Namespace(&'a str),
}

/// One place that needs the name from the module.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Use<'a> {
    form: Form<'a>,
    /// The path as written.
    source: &'a str,
    /// Whether a missing name surely matters here. Other uses only count, so
    /// that an old use that lost its guard is not a new one.
    sure: bool,
}

impl Use<'_> {
    /// Whether `other` is the same but for a local name and what is sure.
    fn same(&self, other: &Use) -> bool {
        self.source == other.source
            && std::mem::discriminant(&self.form) == std::mem::discriminant(&other.form)
    }

    /// The files that win over the module `home` for this path, written in the
    /// file at `user`.
    fn winners(&self, user: Option<&str>, home: &str) -> Vec<String> {
        let mut out = before_index(user, self.source, Some(home));
        if !out.is_empty() {
            // Node tries it before the directory.
            out.extend(
                home.strip_suffix("/index.js")
                    .map(|dir| format!("{dir}.json")),
            );
        }
        out
    }

    /// The `package.json` that decides which file of its directory this path
    /// means; `None` when the path names the file `home` itself.
    fn manifest(&self, user: Option<&str>, home: &str) -> Option<String> {
        let directory = home.strip_suffix("index.js")?;
        let whole = directory.is_empty() || directory.ends_with('/');
        // With the slash it can only name a directory.
        let source = format!("{}/", self.source);
        (whole && resolves_to(user, &source, Some(home)) == Some(true))
            .then(|| format!("{directory}package.json"))
    }
}

/// A `const a = require("./a")`.
struct Binding<'a> {
    local: &'a str,
    source: &'a str,
    /// The id of the declared name.
    declared: usize,
    /// What the declaration is in.
    scope: Range<usize>,
    /// Whether `a.h` was seen.
    used: bool,
    /// Whether each mention of the local so far leaves no doubt.
    sure: bool,
}

impl Binding<'_> {
    /// Take in `node`, a mention of the local. Only reads of members in the
    /// scope of the declaration are clear, and of those of `name` only ones
    /// that throw if it is missing.
    fn see(&mut self, node: Node, src: &str, name: &str) {
        if node.id() == self.declared {
            return;
        }
        let (object, parent) = outside(node);
        let member = parent.filter(|p| {
            p.kind() == "member_expression"
                && is_field(*p, "object", object)
                && self.scope.start <= node.start_byte()
                && node.end_byte() <= self.scope.end
        });
        let Some(member) = member else {
            self.sure = false;
            return;
        };
        let property = node_field(member, "property", src);
        if property == Some(name) {
            self.used = true;
            self.sure &= !is_optional(member) && is_needed(member) && !in_try(member);
        }
        // `a.hasOwnProperty("h")` may ask for the name.
        self.sure &= property.is_some_and(|p| !INHERITED.contains(&p)) && !is_assigned(member);
    }
}

/// A file with new uses of a name that the module `home` no longer exports.
struct Candidate<'f, 'a> {
    user: &'f FileAnalysis<'a>,
    /// The side that dropped the name.
    side: MergeSide,
    name: &'a str,
    home: &'a str,
    /// The sure uses the dropping side has fewer of.
    uses: Vec<Use<'a>>,
}

impl<'a> Candidate<'_, 'a> {
    fn is_reported(&self, out: &[Finding]) -> bool {
        out.iter().any(|o| self.is_same(o))
    }

    fn is_same(&self, o: &Finding) -> bool {
        o.kind == FindingKind::BrokenReference
            && o.path.as_deref() == self.user.path
            && o.symbol == self.name
            && o.side == Some(self.side)
    }

    /// Whether `o` says that the definition of the name is gone.
    fn is_deletion(&self, o: &Finding) -> bool {
        self.is_same(o)
            && o.message
                .strip_prefix('`')
                .and_then(|rest| rest.strip_prefix(self.name))
                .is_some_and(|rest| rest.starts_with("` was renamed or deleted by "))
    }

    /// The finding for the first use.
    fn finding(&self) -> Option<Finding> {
        let Use { form, source, .. } = *self.uses.first()?;
        let (name, home) = (self.name, self.home);
        let added = match form {
            Form::Pattern => format!("const {{ {name} }} = require(\"{source}\")"),
            Form::Member => format!("require(\"{source}\").{name}"),
            Form::Namespace(a) => format!("const {a} = require(\"{source}\"); {a}.{name}"),
        };
        Some(Finding {
            path: self.user.path.map(str::to_string),
            kind: FindingKind::BrokenReference,
            symbol: name.to_string(),
            side: Some(self.side),
            message: format!(
                "{} dropped `{name}` from `module.exports` of `{home}`, but {} added `{added}`",
                self.side.name(),
                self.side.other().name(),
            ),
        })
    }

    /// The `a.js` beside the directory `a` of the module, if every mention of
    /// the name in the merged file is of that file once it exists: taken from
    /// a `require` of it, or a plain name that such a `require` binds at the
    /// top level. `None` if some mention may be of anything else.
    fn all_from(&self) -> Option<String> {
        let src = self.user.src[MERGED];
        let tree = &*self.user.tree(MERGED)?;
        let beside = format!("{}.js", self.home.strip_suffix("/index.js")?);
        // Whether `node` is a `require` that `beside` would win.
        let wins = |node: Node| {
            let call = unwrapped(node);
            call.kind() == "call_expression"
                && node_field(call, "function", src) == Some("require")
                && required(call, src).is_some_and(|source| {
                    before_index(self.user.path, source, Some(self.home)).contains(&beside)
                })
        };
        // Whether `node` is a member of such a module.
        let taken = |node: Node| {
            let node = unwrapped(node);
            node.kind() == "member_expression"
                && node.child_by_field_name("object").is_some_and(wins)
        };
        // Whether `entry` is in the pattern of `const { .. } = require(..)`.
        let unpacked = |entry: Node| {
            let pattern = entry.parent().filter(|p| p.kind() == "object_pattern");
            pattern
                .and_then(|p| Some((p, p.parent()?)))
                .is_some_and(|(pattern, declarator)| {
                    declarator.kind() == "variable_declarator"
                        && is_field(declarator, "name", pattern)
                        && declarator.child_by_field_name("value").is_some_and(wins)
                })
        };
        let top_level = |declarator: Node| {
            declarator
                .parent()
                .and_then(|declaration| declaration.parent())
                .is_some_and(|p| p.kind() == "program")
        };
        let (mut known, mut bound, mut plain) = (true, false, false);
        walk(tree, |node| {
            let named =
                node.kind().contains("identifier") && src.get(node.byte_range()) == Some(self.name);
            let Some(parent) = node.parent().filter(|_| named) else {
                return;
            };
            match node.kind() {
                "shorthand_property_identifier_pattern" => {
                    let own = unpacked(node);
                    known &= own;
                    bound |= own && parent.parent().is_some_and(top_level);
                }
                "property_identifier" => {
                    known &= match parent.kind() {
                        "member_expression" => taken(parent),
                        "pair_pattern" => is_field(parent, "key", node) && unpacked(parent),
                        _ => false,
                    };
                }
                // `import { h as g } from "./a/index"` takes it from there.
                "identifier"
                    if matches!(parent.kind(), "import_specifier" | "export_specifier") =>
                {
                    known = false;
                }
                "identifier" | "shorthand_property_identifier" => {
                    plain = true;
                    bound |= match parent.kind() {
                        "variable_declarator" => {
                            is_field(parent, "name", node)
                                && parent.child_by_field_name("value").is_some_and(taken)
                                && top_level(parent)
                        }
                        "pair_pattern" => {
                            is_field(parent, "value", node)
                                && unpacked(parent)
                                && parent
                                    .parent()
                                    .and_then(|pattern| pattern.parent())
                                    .is_some_and(top_level)
                        }
                        _ => false,
                    };
                }
                _ => known = false,
            }
        });
        (known && (bound || !plain)).then_some(beside)
    }
}

/// The name `name` that `files[home]` no longer exports.
struct Target<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    home: usize,
    name: &'a str,
}

impl<'f, 'a> Target<'f, 'a> {
    /// Each file with a `require` of the name that the other side added; `None`
    /// if that can't be told.
    fn check(&self, side: MergeSide) -> Option<Vec<Candidate<'f, 'a>>> {
        let (x, y) = (side.version(), side.other().version());
        let home = self.files.get(self.home)?.path?;
        // Over all files, so that a use which only moved is not a new one.
        let (mut before, mut after) = (0, 0);
        let mut found = Vec::new();
        for f in self.files {
            if !uses_ts(f.lang) || f.src[x] == f.src[MERGED] {
                continue;
            }
            let dropping = self.uses(f, x)?;
            before += dropping.len();
            let Some(merged) = self.uses(f, MERGED) else {
                continue;
            };
            after += merged.len();
            if merged.len() <= dropping.len() {
                continue;
            }
            let (Some(using), Some(base)) = (self.uses(f, y), self.uses(f, BASE)) else {
                continue;
            };
            if using.len() <= base.len() {
                continue;
            }
            let grew = |matches: &dyn Fn(&Use) -> bool| {
                let count = |uses: &[Use]| uses.iter().filter(|u| matches(u)).count();
                count(&merged) > count(&dropping)
            };
            // Both counts: the new use may be one that is not sure.
            let new = |u: &&Use| {
                u.sure && grew(&|other| u.same(other)) && grew(&|other| other.sure && u.same(other))
            };
            let mut uses: Vec<Use> = merged.iter().filter(new).copied().collect();
            if uses.is_empty() {
                continue;
            }
            // Name the local that is new, not one that was there.
            uses.sort_by_key(|u| !grew(&|other| u == other));
            found.push(Candidate {
                user: f,
                side,
                name: self.name,
                home,
                uses,
            });
        }
        if after <= before || found.is_empty() || self.assigned()? {
            return None;
        }
        Some(found)
    }

    /// Whether a merged file assigns to a member of this name, which may put
    /// it back; `None` if a file can't be read.
    fn assigned(&self) -> Option<bool> {
        for f in self.files {
            let src = f.src[MERGED];
            if !uses_ts(f.lang) || !mentions(src, self.name) {
                continue;
            }
            if !f.tree_ok(MERGED) {
                return None;
            }
            let mut found = false;
            walk(&*f.tree(MERGED)?, |node| {
                let member = match node.kind() {
                    "member_expression" => node_field(node, "property", src),
                    "subscript_expression" => node
                        .child_by_field_name("index")
                        .and_then(|i| plain_string(i, src)),
                    _ => return,
                };
                found |= member == Some(self.name) && is_assigned(node);
            });
            if found {
                return Some(true);
            }
        }
        Some(false)
    }

    /// The places where version `v` of `f` needs the name from the module;
    /// `None` if the file can't be judged.
    fn uses(&self, f: &FileAnalysis<'a>, v: usize) -> Option<Vec<Use<'a>>> {
        let src = f.src[v];
        if !mentions(src, "require") || !mentions(src, self.name) {
            return Some(Vec::new());
        }
        let mocks = [".mock(", ".doMock(", ".setMock("];
        if !f.tree_ok(v) || mocks.iter().any(|m| src.contains(m)) {
            return None;
        }
        let tree = &*f.tree(v)?;
        let mut known = true;
        // Each use with the local name it binds, if any.
        let mut found: Vec<(Use<'a>, Option<&'a str>)> = Vec::new();
        let mut bindings: Vec<Binding<'a>> = Vec::new();
        walk(tree, |node| {
            if !is_name(node) || src.get(node.byte_range()) != Some("require") {
                return;
            }
            let Some(parent) = node.parent() else {
                return;
            };
            match parent.kind() {
                "call_expression" if is_field(parent, "function", node) => {
                    let source = required(parent, src).filter(|s| self.is_home(f.path, s));
                    if let Some(source) = source {
                        self.uses_of(parent, src, source, &mut found);
                        bindings.extend(binding(parent, src, source));
                    }
                }
                "member_expression" if is_field(parent, "object", node) => {}
                "unary_expression" if node_field(parent, "operator", src) == Some("typeof") => {}
                _ => known = false, // It may be another function here.
            }
        });
        if !known {
            return None;
        }
        let locals: HashSet<&str> = found.iter().filter_map(|(_, local)| *local).collect();
        let mut guarded = HashSet::new();
        if !locals.is_empty() || !bindings.is_empty() {
            walk(tree, |node| {
                if !is_name(node) {
                    return;
                }
                let Some(text) = src.get(node.byte_range()) else {
                    return;
                };
                for one in bindings.iter_mut().filter(|b| b.local == text) {
                    one.see(node, src, self.name);
                }
                if let Some(name) = locals.get(text) {
                    if is_tested(node, src) || is_assigned(node) {
                        guarded.insert(*name);
                    }
                }
            });
        }
        found.retain(|(_, local)| !local.is_some_and(|l| guarded.contains(l)));
        let through = bindings.iter().filter(|b| b.used).map(|b| Use {
            form: Form::Namespace(b.local),
            source: b.source,
            sure: b.sure,
        });
        Some(found.into_iter().map(|(u, _)| u).chain(through).collect())
    }

    /// Add what `call`, a `require` of the module, takes the name for.
    fn uses_of(
        &self,
        call: Node,
        src: &'a str,
        source: &'a str,
        found: &mut Vec<(Use<'a>, Option<&'a str>)>,
    ) {
        let of = |form| Use {
            form,
            source,
            sure: true,
        };
        let (value, Some(parent)) = outside(call) else {
            return;
        };
        if parent.kind() == "variable_declarator" && is_field(parent, "value", value) {
            let pattern = parent
                .child_by_field_name("name")
                .filter(|n| n.kind() == "object_pattern");
            let Some(pattern) = pattern else {
                return;
            };
            let mut c = pattern.walk();
            for entry in pattern.named_children(&mut c) {
                let local = match entry.kind() {
                    "shorthand_property_identifier_pattern"
                        if src.get(entry.byte_range()) == Some(self.name) =>
                    {
                        Some(self.name)
                    }
                    "pair_pattern" => {
                        let key = entry.child_by_field_name("key");
                        if key.and_then(|k| key_name(k, src)) != Some(self.name) {
                            continue;
                        }
                        match entry.child_by_field_name("value") {
                            Some(v) if v.kind() == "identifier" => src.get(v.byte_range()),
                            Some(v) if matches!(v.kind(), "object_pattern" | "array_pattern") => {
                                None
                            }
                            _ => continue, // It has a default.
                        }
                    }
                    _ => continue,
                };
                if !in_try(call) {
                    found.push((of(Form::Pattern), local));
                }
            }
            return;
        }
        if parent.kind() != "member_expression"
            || !is_field(parent, "object", value)
            || node_field(parent, "property", src) != Some(self.name)
            || is_optional(parent)
        {
            return;
        }
        let (value, Some(around)) = outside(parent) else {
            return;
        };
        let bound = |field: &str| {
            around
                .child_by_field_name(field)
                .filter(|n| n.kind() == "identifier")
                .and_then(|n| src.get(n.byte_range()))
        };
        let local = match around.kind() {
            "variable_declarator" if is_field(around, "value", value) => bound("name"),
            "assignment_expression" if is_field(around, "right", value) => bound("left"),
            "call_expression" if is_field(around, "function", value) && !is_optional(around) => {
                None
            }
            "member_expression" if is_field(around, "object", value) && !is_optional(around) => {
                None
            }
            "new_expression" if is_field(around, "constructor", value) => None,
            "pair" if is_field(around, "value", value) => None,
            "return_statement" => None,
            _ => return, // It may be a test of the name.
        };
        // `h = require("./a").h` assigns the local itself, so `uses` drops it.
        if !in_try(call) {
            found.push((of(Form::Member), local));
        }
    }

    /// Whether `source`, required in the file at `importer`, is the module and
    /// no other file of the merge.
    fn is_home(&self, importer: Option<&str>, source: &str) -> bool {
        let names = |f: &FileAnalysis| {
            uses_ts(f.lang) && resolves_to(importer, source, f.path) == Some(true)
        };
        let Some(home) = self.files.get(self.home).filter(|f| names(f)) else {
            return false;
        };
        // `resolves_to` ignores extensions, but `require` only adds `.js`.
        let extension = match extension(source) {
            Some(e @ ("js" | "cjs" | "jsx")) => e,
            Some("mjs" | "ts" | "tsx" | "mts" | "cts") => return false,
            _ => "js",
        };
        home.path.and_then(self::extension) == Some(extension)
            && self.files.iter().filter(|f| names(f)).count() == 1
    }
}

/// What follows the last dot of the last part of `path`.
fn extension(path: &str) -> Option<&str> {
    let file = path.rsplit('/').next()?;
    file.rsplit_once('.').map(|(_, extension)| extension)
}

/// The path in `require("path")`; `None` for any other arguments.
fn required<'a>(call: Node, src: &'a str) -> Option<&'a str> {
    if is_optional(call) {
        return None;
    }
    let arguments = call.child_by_field_name("arguments")?;
    let mut c = arguments.walk();
    let mut given = arguments
        .named_children(&mut c)
        .filter(|n| n.kind() != "comment");
    let source = given.next()?;
    if given.next().is_some() {
        return None;
    }
    plain_string(source, src)
}

/// The binding if `call`, a `require` of `source`, is the value of a `const a`.
fn binding<'a>(call: Node, src: &'a str, source: &'a str) -> Option<Binding<'a>> {
    let (value, declarator) = outside(call);
    let declarator =
        declarator.filter(|p| p.kind() == "variable_declarator" && is_field(*p, "value", value))?;
    let name = declarator
        .child_by_field_name("name")
        .filter(|n| n.kind() == "identifier")?;
    Some(Binding {
        local: src.get(name.byte_range())?,
        source,
        declared: name.id(),
        scope: declarator.parent()?.parent()?.byte_range(),
        used: false,
        sure: !in_try(call),
    })
}

fn in_try(node: Node) -> bool {
    std::iter::successors(node.parent(), |n| n.parent()).any(|n| n.kind() == "try_statement")
}

/// Whether the code throws if `node` is `undefined`: it is called, created or
/// has a member read.
fn is_needed(node: Node) -> bool {
    let (node, Some(parent)) = outside(node) else {
        return false;
    };
    match parent.kind() {
        "call_expression" => is_field(parent, "function", node) && !is_optional(parent),
        "member_expression" => is_field(parent, "object", node) && !is_optional(parent),
        "new_expression" => is_field(parent, "constructor", node),
        _ => false,
    }
}

/// Whether `node` is a plain name, not a member or a key.
fn is_name(node: Node) -> bool {
    matches!(
        node.kind(),
        "identifier" | "shorthand_property_identifier" | "shorthand_property_identifier_pattern"
    )
}

/// `node` with the parentheses around it, and what that is in.
fn outside(mut node: Node) -> (Node, Option<Node>) {
    loop {
        let parent = node.parent();
        match parent {
            Some(p) if unwrapped(p).id() != p.id() => node = p,
            _ => return (node, parent),
        }
    }
}

/// Whether the code asks if the value `node` is there.
fn is_tested(node: Node, src: &str) -> bool {
    let (node, Some(parent)) = outside(node) else {
        return false;
    };
    match parent.kind() {
        "unary_expression" => {
            matches!(node_field(parent, "operator", src), Some("typeof" | "!"))
        }
        "binary_expression" => matches!(
            node_field(parent, "operator", src),
            Some("||" | "&&" | "??" | "==" | "===" | "!=" | "!==" | "in" | "instanceof")
        ),
        "member_expression" | "subscript_expression" => {
            is_field(parent, "object", node) && is_optional(parent)
        }
        "call_expression" => is_field(parent, "function", node) && is_optional(parent),
        // The parentheses of `if (h)` are part of its condition.
        "if_statement" | "while_statement" | "do_statement" | "ternary_expression" => {
            is_field(parent, "condition", node)
        }
        _ => false,
    }
}

/// Whether `node` is assigned to, also as part of a pattern.
fn is_assigned(node: Node) -> bool {
    let (mut node, mut parent) = outside(node);
    while let Some(p) = parent {
        match p.kind() {
            "object_pattern" | "array_pattern" | "rest_pattern" => {}
            "pair_pattern" if is_field(p, "value", node) => {}
            "assignment_pattern" | "object_assignment_pattern" if is_field(p, "left", node) => {}
            "assignment_expression" | "augmented_assignment_expression" | "for_in_statement" => {
                return is_field(p, "left", node);
            }
            "update_expression" => return true,
            _ => return false,
        }
        (node, parent) = (p, p.parent());
    }
    false
}

/// Whether a call or member access has a `?.` of its own.
fn is_optional(node: Node) -> bool {
    let mut c = node.walk();
    let found = node
        .children(&mut c)
        .any(|n| matches!(n.kind(), "optional_chain" | "?."));
    found
}

fn is_field(parent: Node, field: &str, node: Node) -> bool {
    parent
        .child_by_field_name(field)
        .is_some_and(|n| n.id() == node.id())
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, FileVersions};
    use super::run;

    /// The findings of a merge in which theirs edits `a.js` from `base` to
    /// `theirs` and ours adds `b.js`, and how many parses they took.
    fn check(base: &str, theirs: &str, user: &str) -> (usize, usize) {
        let versions = [
            FileVersions {
                path: "a.js",
                base,
                ours: base,
                theirs,
                merged: theirs,
            },
            FileVersions {
                path: "b.js",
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
    fn it_parses_nothing_unless_a_required_key_was_dropped() {
        let user = "const { h } = require(\"./a\");\n\nmodule.exports = h();\n";
        let base = "function h() {\n  return 1;\n}\nfunction g() {\n  return h();\n}\nmodule.exports = { h, g };\n";
        for (name, theirs) in [
            ("a function body", base.replace("return 1", "return 2")),
            ("an added key", base.replace("{ h, g }", "{ h, g, k: 1 }")),
            ("reordered keys", base.replace("{ h, g }", "{ g, h }")),
            ("nobody requires it", base.replace("{ h, g }", "{ h }")),
        ] {
            assert_ne!(base, theirs, "{name}");
            assert_eq!(check(base, &theirs, user), (0, 0), "{name}");
        }
        let (found, parses) = check(base, &base.replace("{ h, g }", "{ g }"), user);
        assert_eq!(found, 1);
        assert!(parses > 0, "the counts above would miss a parse");
    }

    #[test]
    fn it_parses_nothing_unless_a_required_export_line_was_dropped() {
        let user = "const a = require(\"./a\");\n\nmodule.exports = a.h();\n";
        let (h, g) = ("exports.h = () => 1;\n", "module.exports.g = () => 2;\n");
        let base = format!("{h}{g}");
        for (name, theirs) in [
            ("a function body", base.replace('1', "3")),
            ("an added export", format!("{base}exports.k = 1;\n")),
            ("reordered lines", format!("{g}{h}")),
            ("nobody requires it", h.to_string()),
        ] {
            assert_ne!(base, theirs, "{name}");
            assert_eq!(check(&base, &theirs, user), (0, 0), "{name}");
        }
        let (found, parses) = check(&base, g, user);
        assert_eq!(found, 1);
        assert!(parses > 0, "the counts above would miss a parse");
    }

    #[test]
    fn it_parses_nothing_unless_a_required_line_after_the_object_was_dropped() {
        let user = "const { h } = require(\"./a\");\n\nmodule.exports = h();\n";
        let object = "module.exports = {};\n";
        let h = "module.exports.h = () => 1;\n";
        let g = "module.exports.g = () => 2;\n";
        let base = format!("{object}{h}{g}");
        for (name, theirs) in [
            ("a function body", base.replace('1', "3")),
            ("an added line", format!("{base}module.exports.k = 1;\n")),
            ("reordered lines", format!("{object}{g}{h}")),
            ("nobody requires it", format!("{object}{h}")),
        ] {
            assert_ne!(base, theirs, "{name}");
            assert_eq!(check(&base, &theirs, user), (0, 0), "{name}");
        }
        let (found, parses) = check(&base, &format!("{object}{g}"), user);
        assert_eq!(found, 1);
        assert!(parses > 0, "the counts above would miss a parse");
    }
}
