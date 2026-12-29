//! Which enum or trait a Rust path leads to, for the checks that compare a
//! use with its definition ([`super::exhaustive_rust`], [`super::impls_rust`]).
//!
//! Only the merge's files are known, so a path is followed through a file's
//! own modules or one `use`, and anything unclear is `None`. Names are compared
//! without a raw identifier's `r#`.

use super::{FileAnalysis, LazyTree, BASE, MERGED, OURS, THEIRS};
use std::collections::{BTreeMap, HashSet};
use tree_sitter::Node;

// ---------------------------------------------------------------- Files

/// A Rust file of the merge and where it sits in its crate.
pub(super) struct RustFile<'t, 'a> {
    pub(super) path: Option<&'a str>,
    pub(super) src: [&'a str; 4],
    pub(super) trees: [LazyTree<'t>; 4],
    /// The path up to `src`, or the file itself when it is a crate root of
    /// its own (`tests/x.rs`, `src/bin/x.rs`); empty without a path.
    krate: String,
    /// The module path in that crate (`src/a/b.rs` -> `[a, b]`).
    module: Vec<&'a str>,
}

impl<'t, 'a> RustFile<'t, 'a> {
    /// `None` when a version has no usable tree.
    pub(super) fn new(f: &'t FileAnalysis<'a>) -> Option<Self> {
        let versions = [BASE, OURS, THEIRS, MERGED];
        if !versions.iter().all(|&v| f.tree_ok(v)) {
            return None;
        }
        let (krate, module) = place(f.path.unwrap_or_default());
        Some(RustFile {
            path: f.path,
            src: f.src,
            trees: versions.map(|v| f.lazy_tree(v)),
            krate,
            module,
        })
    }

    /// The full path of inline module `scope` of this file.
    fn full(&self, scope: &[&'a str]) -> Vec<&'a str> {
        [self.module.as_slice(), scope].concat()
    }
}

/// The crate and module path of the file at `path`.
fn place(path: &str) -> (String, Vec<&str>) {
    let own_crate = (path.to_string(), Vec::new());
    let comps: Vec<&str> = path
        .split(['/', '\\'])
        .filter(|c| !c.is_empty() && *c != ".")
        .collect();
    let Some(i) = comps.iter().rposition(|c| *c == "src") else {
        return own_crate;
    };
    let mut module = comps[i + 1..].to_vec();
    if module.is_empty() || (module.len() > 1 && module[0] == "bin") {
        return own_crate;
    }
    if let Some(last) = module.last_mut() {
        *last = last.strip_suffix(".rs").unwrap_or(last);
    }
    match module.as_slice() {
        ["lib" | "main"] => module.clear(),
        [.., "mod"] => {
            module.pop();
        }
        _ => {}
    }
    (comps[..=i].join("/"), module)
}

/// Whether a text that can't be parsed may define `name` with `keyword`.
pub(super) fn may_define(opaque: &[&str], keyword: &str, name: &str) -> bool {
    let written = [format!("{keyword} {name}"), format!("{keyword} r#{name}")];
    opaque
        .iter()
        .any(|t| written.iter().any(|w| t.contains(w.as_str())))
}

pub(super) fn text<'a>(n: Node, src: &'a str) -> Option<&'a str> {
    src.get(n.byte_range())
}

pub(super) fn field_text<'a>(n: Node, field: &str, src: &'a str) -> Option<&'a str> {
    text(n.child_by_field_name(field)?, src)
}

/// The name in `field`, without a raw identifier's `r#`.
pub(super) fn name<'a>(n: Node, field: &str, src: &'a str) -> Option<&'a str> {
    field_text(n, field, src).map(plain)
}

fn plain(name: &str) -> &str {
    name.strip_prefix("r#").unwrap_or(name)
}

/// The segments of a written path. One that is no plain name (`<T as X>`, or
/// empty for a leading `::`) matches no module, enum or trait.
pub(super) fn segments(path: &str) -> Vec<&str> {
    path.split("::").map(|s| plain(s.trim())).collect()
}

/// The children of `n` without comments, anonymous nodes included.
pub(super) fn children(n: Node) -> Vec<Node> {
    let mut c = n.walk();
    n.children(&mut c).filter(|n| !n.is_extra()).collect()
}

/// The inline `mod`s around `node`, outermost first, and whether it sits in
/// some other item of the innermost one (a function, an `impl`). `None` for a
/// `mod` inside such an item: no path leads there.
pub(super) fn scope<'a>(node: Node, src: &'a str) -> Option<(Vec<&'a str>, bool)> {
    let mut mods = Vec::new();
    let mut nested = false;
    let mut parent = node.parent();
    while let Some(n) = parent {
        match n.kind() {
            "mod_item" => mods.push(name(n, "name", src)?),
            "source_file" | "declaration_list" => {}
            _ if mods.is_empty() => nested = true,
            _ => return None,
        }
        parent = n.parent();
    }
    mods.reverse();
    Some((mods, nested))
}

// ---------------------------------------------------------------- Names

/// What the paths of a check lead to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Target {
    Enum,
    Trait,
}

/// What one version of a file binds, as far as paths to a [`Target`] need it.
pub(super) struct Names<'a> {
    target: Target,
    /// What else may have the target's name (types, modules), wherever it is.
    others: HashSet<&'a str>,
    uses: Vec<Use<'a>>,
    /// The inline modules with a `use super::*`.
    super_globs: Vec<Vec<&'a str>>,
    /// A `use ..::*` inside a function that may shadow any name there.
    local_glob: bool,
    /// Each `mod`: the inline modules around it, and its name.
    mods: Vec<(Vec<&'a str>, &'a str)>,
}

/// One name a `use` binds.
struct Use<'a> {
    alias: &'a str,
    path: Vec<&'a str>,
    /// The inline modules around it; `None` inside a function.
    scope: Option<Vec<&'a str>>,
}

impl<'a> Names<'a> {
    pub(super) fn new(target: Target) -> Self {
        Names {
            target,
            others: HashSet::new(),
            uses: Vec::new(),
            super_globs: Vec::new(),
            local_glob: false,
            mods: Vec::new(),
        }
    }

    pub(super) fn add(&mut self, node: Node, src: &'a str) {
        match node.kind() {
            "struct_item" | "union_item" | "type_item" => {
                self.others.extend(name(node, "name", src));
            }
            // Never the target's own kind: nothing would resolve.
            "trait_item" | "associated_type" | "type_parameter" if self.target == Target::Enum => {
                self.others.extend(name(node, "name", src));
            }
            "enum_item" if self.target == Target::Trait => {
                self.others.extend(name(node, "name", src));
            }
            "extern_crate_declaration" => {
                self.others.extend(name(node, "name", src));
                self.others.extend(name(node, "alias", src));
            }
            "mod_item" => {
                let Some(name) = name(node, "name", src) else {
                    return;
                };
                self.others.insert(name);
                if let Some((scope, false)) = scope(node, src) {
                    self.mods.push((scope, name));
                }
            }
            "use_declaration" => {
                let scope = scope(node, src).and_then(|(s, nested)| (!nested).then_some(s));
                if let Some(arg) = node.child_by_field_name("argument") {
                    self.add_use(arg, src, scope);
                }
            }
            _ => {}
        }
    }

    fn add_use(&mut self, arg: Node, src: &'a str, scope: Option<Vec<&'a str>>) {
        let mut todo = vec![(arg, Vec::new())];
        while let Some((node, prefix)) = todo.pop() {
            let joined = |n: Option<Node>| {
                let mut path: Vec<&'a str> = prefix.clone();
                path.extend(n.and_then(|n| text(n, src)).into_iter().flat_map(segments));
                path
            };
            match node.kind() {
                "use_list" => {
                    todo.extend(children(node).into_iter().map(|n| (n, prefix.clone())));
                }
                "scoped_use_list" => {
                    let path = joined(node.child_by_field_name("path"));
                    todo.extend(node.child_by_field_name("list").map(|l| (l, path)));
                }
                "use_wildcard" => {
                    let path = joined(node.named_child(0));
                    match &scope {
                        Some(s) if path == ["super"] => self.super_globs.push(s.clone()),
                        Some(_) => {}
                        // `use E::*` only brings in variants, which hide no
                        // enum; next to a trait's impl it stays unclear.
                        None => {
                            let variants = self.target == Target::Enum
                                && path
                                    .last()
                                    .is_some_and(|l| l.starts_with(char::is_uppercase));
                            self.local_glob |= !variants;
                        }
                    }
                }
                "identifier" | "scoped_identifier" | "self" | "use_as_clause" => {
                    let alias = name(node, "alias", src);
                    let mut path = joined(match node.kind() {
                        "use_as_clause" => node.child_by_field_name("path"),
                        _ => Some(node),
                    });
                    if path.last() == Some(&"self") {
                        path.pop(); // `use a::{self}` binds `a`.
                    }
                    if let Some(alias) = alias.or(path.last().copied()) {
                        self.uses.push(Use {
                            alias,
                            path,
                            scope: scope.clone(),
                        });
                    }
                }
                _ => {}
            }
        }
    }
}

/// Where a path is written: version `v` of a file, in inline module `scope`.
pub(super) struct At<'n, 'a> {
    pub(super) v: usize,
    pub(super) file: usize,
    pub(super) names: &'n Names<'a>,
    pub(super) scope: Vec<&'a str>,
    /// Inside a function of that module.
    pub(super) nested: bool,
}

// ---------------------------------------------------------------- Resolution

/// Where an item is defined in one version.
pub(super) struct Home<'a> {
    pub(super) file: usize,
    /// The inline `mod`s around it.
    pub(super) scope: Vec<&'a str>,
}

/// An item every version defines once.
pub(super) trait Versions<'a> {
    fn home(&self, v: usize) -> &Home<'a>;
}

/// Follows paths in the merge's files to `items`, which are found by name.
pub(super) struct Resolver<'m, 't, 'a, D> {
    pub(super) files: &'m [RustFile<'t, 'a>],
    pub(super) items: &'m BTreeMap<&'a str, D>,
    /// Whether some file may be a module its path does not show.
    moved: bool,
}

impl<'m, 't, 'a, D: Versions<'a>> Resolver<'m, 't, 'a, D> {
    pub(super) fn new(files: &'m [RustFile<'t, 'a>], items: &'m BTreeMap<&'a str, D>) -> Self {
        Resolver {
            files,
            items,
            // A `#[path]` module is not where its file's path says.
            moved: files
                .iter()
                .any(|f| f.src.iter().any(|s| s.contains("#[path"))),
        }
    }

    /// The item of [`Resolver::items`] that `path` leads to.
    pub(super) fn resolve(&self, path: &[&'a str], at: &At<'_, 'a>) -> Option<&'a str> {
        let [name] = path else {
            return self.resolve_modules(path, at);
        };
        if (at.nested && at.names.local_glob) || at.names.others.contains(name) {
            return None;
        }
        let mut uses = at.names.uses.iter().filter(|u| u.alias == *name);
        if let Some(u) = uses.next() {
            let here = u.scope.as_ref() == Some(&at.scope);
            return (here && uses.next().is_none())
                .then(|| self.resolve_modules(&u.path, at))
                .flatten();
        }
        let (name, item) = self.items.get_key_value(name)?;
        let def = item.home(at.v);
        let above = || {
            at.scope.split_last().is_some_and(|(_, up)| def.scope == up)
                && at.names.super_globs.contains(&at.scope)
        };
        (def.file == at.file && (def.scope == at.scope || above())).then_some(*name)
    }

    /// [`resolve`](Self::resolve) for a path through modules (`crate::m::E`).
    fn resolve_modules(&self, path: &[&'a str], at: &At<'_, 'a>) -> Option<&'a str> {
        let (name, mods) = path.split_last()?;
        let (first, rest) = mods.split_first()?;
        let file = &self.files[at.file];
        let mut module = file.full(&at.scope);
        match *first {
            // Outside `src` (or without a path) the file may be any module of
            // its crate, not the root.
            "crate" if Some(file.krate.as_str()) == file.path || file.path.is_none() => {
                return None;
            }
            "crate" => module.clear(),
            "self" => {}
            "super" => {
                module.pop()?;
            }
            child => {
                let declared = |(s, n): &(Vec<&str>, &str)| *s == at.scope && *n == child;
                if !at.names.mods.iter().any(declared) {
                    return None; // Another crate, or an import.
                }
                module.push(child);
            }
        }
        for seg in rest {
            match *seg {
                "super" => {
                    module.pop()?;
                }
                seg => module.push(seg),
            }
        }
        let (name, item) = self.items.get_key_value(name)?;
        let def = item.home(at.v);
        let home = &self.files[def.file];
        // `lib.rs` and `main.rs` are roots of two crates.
        let reachable = def.file == at.file
            || (!self.moved && !(file.module.is_empty() && home.module.is_empty()));
        (reachable && home.krate == file.krate && home.full(&def.scope) == module).then_some(*name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_files_place_in_its_crate() {
        for (path, krate, module) in [
            ("src/lib.rs", "src", &[][..]),
            ("src/main.rs", "src", &[]),
            ("src/a/b.rs", "src", &["a", "b"]),
            ("src/a/mod.rs", "src", &["a"]),
            ("crates/x/src/a.rs", "crates/x/src", &["a"]),
            // Crate roots of their own.
            ("src/bin/x.rs", "src/bin/x.rs", &[]),
            ("tests/x.rs", "tests/x.rs", &[]),
            ("", "", &[]),
        ] {
            assert_eq!(place(path), (krate.to_string(), module.to_vec()), "{path}");
        }
    }

    #[test]
    fn segments_are_plain_names() {
        assert_eq!(segments("r#a::b"), ["a", "b"]);
        assert_eq!(segments("a :: r#b"), ["a", "b"]);
        assert_eq!(segments("::a"), ["", "a"]);
    }

    #[test]
    fn an_opaque_text_may_define_either_form() {
        for (text, want) in [
            ("enum E {", true),
            ("enum r#E {", true),
            ("trait E {", false),
            ("enum F {", false),
        ] {
            assert_eq!(may_define(&["", text], "enum", "E"), want, "{text}");
        }
        assert!(!may_define(&[], "enum", "E"));
    }
}
