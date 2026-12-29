//! Providers that both sides add to a top-level Go `wire.NewSet(...)`.
//!
//! The arguments of `NewSet` of `github.com/google/wire` are a set: their
//! order means nothing. When each side only adds plain names to it
//! (`ProvideX` or `pkg.ProvideX`), one on a line of its own, [`merge`] keeps
//! them all, ours before theirs where both stand at one place. What the base
//! holds may be anything (`wire.Bind(...)`, comments, blank lines), as long as
//! neither side touched it.
//!
//! It declines, so the line merge's conflict stays, for:
//!
//! - any other function (arguments go by position) and any other `wire`;
//! - an added line that is more than a plain name and a comma, such as a
//!   `wire.Bind`, a comment or a blank line;
//! - a line of the set that a side removed, moved or edited;
//! - a provider that is there twice, whatever its package is called in each
//!   file, and one whose lines elsewhere in the file the other side changed;
//! - a name that is a set itself, as far as one file shows it (`pkg.OtherSet`,
//!   or a variable of the file): it may hold the other side's provider;
//! - a package name that doesn't mean the same import on both sides.
//!
//! Known limit: two different providers of one type, or a set of another
//! package whose name doesn't say so, can't be seen here. `wire` itself
//! reports both when it generates the injector.

use super::{mentions, object_keys};
use crate::parse::{named_children, parse_with_tree, Parsed};
use crate::{EntityKind, Language};
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

const WIRE: &str = "github.com/google/wire";

/// Merge the unit `texts` (`[base, ours, theirs]`) of `files` (the three whole
/// files), whose line merge conflicts. The imports, which say what `wire` and
/// a provider's package are, are read from `files`.
pub(super) fn merge(
    texts: [&str; 3],
    kind: EntityKind,
    lang: Language,
    files: [&str; 3],
) -> Option<String> {
    if lang != Language::Go
        || kind != EntityKind::Constant
        || !texts.iter().all(|t| t.contains("NewSet"))
    {
        return None;
    }
    let [base, ours, theirs] = texts;
    let ours_added = added(base, ours)?;
    let theirs_added = added(base, theirs)?;
    let merged = weave(base, &ours_added, &theirs_added);

    let before = Set::read(base)?;
    let ours_names = names(&ours_added)?;
    let theirs_names = names(&theirs_added)?;
    let all_names: Vec<&str> = ours_names.iter().chain(&theirs_names).copied().collect();
    for (text, names) in [
        (ours, &ours_names),
        (theirs, &theirs_names),
        (&merged, &all_names),
    ] {
        if !Set::read(text)?.is_with(&before, names) {
            return None;
        }
    }

    let files = [
        File::read(files[0])?,
        File::read(files[1])?,
        File::read(files[2])?,
    ];
    if !files
        .iter()
        .all(|f| f.imports.get(&before.operand).is_some_and(|p| p == WIRE))
    {
        return None;
    }
    let [base_file, ours_file, theirs_file] = &files;
    let mut seen = HashSet::new();
    for (name, _) in before.args.iter().filter(|(_, plain)| *plain) {
        let provider = base_file.provider(name)?;
        // The same words must mean the same provider in every version.
        if ours_file.provider(name)? != provider || theirs_file.provider(name)? != provider {
            return None;
        }
        if !seen.insert(provider) {
            return None;
        }
    }
    for (names, side, other) in [
        (&ours_names, ours_file, theirs_file),
        (&theirs_names, theirs_file, ours_file),
    ] {
        for name in names {
            let provider = side.provider(name)?;
            if !reads_alike(name, provider, base_file, other)
                || files.iter().any(|f| f.variables.contains(*name))
                || !same_uses(provider.1, base_file.text, other.text)
                || !seen.insert(provider)
            {
                return None;
            }
        }
    }
    Some(merged)
}

/// The lines `side` adds to `base`: one list before each line of the base and
/// one after the last. `None` if it did anything else, or nothing.
fn added<'a>(base: &str, side: &'a str) -> Option<Vec<Vec<&'a str>>> {
    let mut rest = base.split_inclusive('\n').peekable();
    let mut gaps = vec![Vec::new()];
    for line in side.split_inclusive('\n') {
        if rest.next_if_eq(&line).is_some() {
            gaps.push(Vec::new());
        } else {
            provider_name(line)?;
            gaps.last_mut()?.push(line);
        }
    }
    let changed = gaps.iter().any(|g| !g.is_empty());
    (rest.next().is_none() && changed).then_some(gaps)
}

/// The names on the lines [`added`] found.
fn names<'a>(gaps: &[Vec<&'a str>]) -> Option<Vec<&'a str>> {
    gaps.iter().flatten().map(|l| provider_name(l)).collect()
}

/// `X` or `pkg.X` if that and a comma are all of `line`, and it isn't called
/// a set.
fn provider_name(line: &str) -> Option<&str> {
    let name = line.strip_suffix('\n')?.trim().strip_suffix(',')?;
    let last = match name.split_once('.') {
        Some((package, last)) => {
            is_identifier(package).then_some(())?;
            last
        }
        None => name,
    };
    (is_identifier(last) && !is_set_name(last)).then_some(name)
}

fn is_identifier(s: &str) -> bool {
    !s.starts_with(|c: char| c.is_ascii_digit())
        && !s.is_empty()
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Whether `Set` is a word of `name`: `WireSet` or `SetForTests`, but not
/// `ProvideSettings`.
fn is_set_name(name: &str) -> bool {
    name == "set"
        || name.match_indices("Set").any(|(at, word)| {
            !name[at + word.len()..].starts_with(|c: char| c.is_ascii_lowercase())
        })
}

/// `base` with the lines both sides added, ours first, byte for byte.
fn weave(base: &str, ours: &[Vec<&str>], theirs: &[Vec<&str>]) -> String {
    let mut out = String::new();
    let mut lines = base.split_inclusive('\n');
    for (ours, theirs) in ours.iter().zip(theirs) {
        out.extend(ours.iter().chain(theirs).copied());
        out.push_str(lines.next().unwrap_or(""));
    }
    out
}

/// What a `var` set to one `<operand>.NewSet(...)` holds.
struct Set {
    operand: String,
    /// Each argument, and whether it is a plain name.
    args: Vec<(String, bool)>,
}

impl Set {
    fn read(unit: &str) -> Option<Self> {
        let (parsed, src, _) = object_keys::go_parse(unit)?;
        let text = |n: Node| src.get(n.byte_range()).map(str::to_owned);
        let decl = only(parsed.tree.root_node())?;
        let mut spec = only(of_kind(decl, "var_declaration")?)?;
        if spec.kind() == "var_spec_list" {
            spec = only(spec)?;
        }
        let spec = of_kind(spec, "var_spec")?;
        let mut cursor = spec.walk();
        if spec.children_by_field_name("name", &mut cursor).count() != 1 {
            return None;
        }
        let call = of_kind(only(spec.child_by_field_name("value")?)?, "call_expression")?;
        let function = of_kind(call.child_by_field_name("function")?, "selector_expression")?;
        let operand = of_kind(function.child_by_field_name("operand")?, "identifier")?;
        if text(function.child_by_field_name("field")?)? != "NewSet" {
            return None;
        }
        let args = code_children(call.child_by_field_name("arguments")?)
            .map(|n| {
                let plain = matches!(n.kind(), "identifier" | "selector_expression");
                Some((text(n)?, plain))
            })
            .collect::<Option<_>>()?;
        Some(Self {
            operand: text(operand)?,
            args,
        })
    }

    /// Whether this is `base` with the arguments `names` added, each a plain
    /// name, and nothing else.
    fn is_with(&self, base: &Self, names: &[&str]) -> bool {
        let is_new = |arg: &&(String, bool)| arg.1 && names.contains(&arg.0.as_str());
        self.operand == base.operand
            && self.args.len() == base.args.len() + names.len()
            && self.args.iter().filter(|a| !is_new(a)).eq(&base.args)
    }
}

/// What a whole file says about the names in it.
struct File<'a> {
    text: &'a str,
    /// Each imported package's name in this file, and its path.
    imports: HashMap<String, String>,
    /// The top-level `var`s and `const`s.
    variables: HashSet<String>,
}

impl<'a> File<'a> {
    /// `None` if it doesn't parse, or has a dot import or one name for two
    /// imports.
    fn read(text: &'a str) -> Option<Self> {
        let Parsed { tree, .. } = parse_with_tree(Language::Go, text).ok()?;
        let mut imports = HashMap::new();
        let mut variables = HashSet::new();
        for decl in code_children(tree.root_node()) {
            let specs = code_children(decl).flat_map(|n| match n.kind() {
                "import_spec_list" | "var_spec_list" => code_children(n).collect(),
                _ => vec![n],
            });
            match decl.kind() {
                "import_declaration" => {
                    for spec in specs {
                        let path = text.get(spec.child_by_field_name("path")?.byte_range())?;
                        let path = path.trim_matches(['"', '`']);
                        let name = match spec.child_by_field_name("name") {
                            Some(alias) => text.get(alias.byte_range())?,
                            None => import_name(path)?,
                        };
                        if name == "." {
                            return None;
                        }
                        if name != "_" && imports.insert(name.to_owned(), path.to_owned()).is_some()
                        {
                            return None;
                        }
                    }
                }
                "var_declaration" | "const_declaration" => {
                    for spec in specs {
                        let mut cursor = spec.walk();
                        for name in spec.children_by_field_name("name", &mut cursor) {
                            variables.insert(text.get(name.byte_range())?.to_owned());
                        }
                    }
                }
                _ => {}
            }
        }
        Some(Self {
            text,
            imports,
            variables,
        })
    }

    /// The import path (empty for this package) and the name of the provider
    /// that `name` means in this file. `None` for one of `wire` itself.
    fn provider<'s>(&'s self, name: &'s str) -> Option<(&'s str, &'s str)> {
        let Some((package, last)) = name.split_once('.') else {
            return Some(("", name));
        };
        let path = self.imports.get(package)?;
        (path != WIRE).then_some((path, last))
    }
}

/// The name an import has without an alias: the path's last element, skipping
/// a major version (as `go_import_name` in `checks/arity.rs`).
fn import_name(path: &str) -> Option<&str> {
    let mut parts = path.rsplit('/');
    let last = parts.next()?;
    let major = last
        .strip_prefix('v')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    let name = if major { parts.next()? } else { last };
    (!name.is_empty()).then_some(name)
}

/// Whether `name`, which one side added and which means `provider` there,
/// means that beside the `other` side's imports too: that side has the same
/// import, or neither it nor the base has the name or the path.
fn reads_alike(name: &str, provider: (&str, &str), base: &File, other: &File) -> bool {
    let Some((package, _)) = name.split_once('.') else {
        return true;
    };
    match other.imports.get(package) {
        Some(path) => path == provider.0,
        None => {
            !base.imports.contains_key(package) && !other.imports.values().any(|p| p == provider.0)
        }
    }
}

/// Whether the lines that mention `name` are the same in both texts. If not,
/// the other side removed, renamed or used the provider somewhere else.
fn same_uses(name: &str, base: &str, other: &str) -> bool {
    let of = |line: &&str| mentions(line, name);
    base.lines().filter(of).eq(other.lines().filter(of))
}

/// The children of `node` that aren't comments.
fn code_children(node: Node) -> impl Iterator<Item = Node> {
    named_children(node)
        .into_iter()
        .filter(|n| n.kind() != "comment")
}

/// The one child of `node` that isn't a comment.
fn only(node: Node) -> Option<Node> {
    let mut children = code_children(node);
    children.next().filter(|_| children.next().is_none())
}

fn of_kind<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    (node.kind() == kind).then_some(node)
}
