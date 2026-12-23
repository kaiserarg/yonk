//! Refactor scanner for Rust (see `scan`).
//!
//! The target is a module-level free `fn` of the defining file. A file is in
//! scope when it is that file, or when it reaches the target's module from
//! the same crate (`crate::a::b::foo`, `super::foo`, `self::..`, a `use` of
//! the function or of its module, a glob import of its module) or, for the
//! integration tests, benches, examples and `src/bin` binaries of the same
//! package, through the library's name (`my_crate::a::b::foo`).
//!
//! A file-level `pub use a::foo;` (or `pub use a::*;`) re-exports the
//! function from that file's module: `plan` adds it to the target's modules
//! (`Target::via`), so `crate::foo` and `my_crate::foo` are followed too. A
//! private `use a::foo;` is visible to the module's descendants, so a file
//! that has one and declares child files (`mod x;`) is added as well. An
//! import in an inline module that other files could reach can't be recorded
//! that way and is refused.
//!
//! Module paths come from file paths: `<root>/src/lib.rs` and
//! `<root>/src/main.rs` are `crate`, `<root>/src/a/b.rs` and
//! `<root>/src/a/b/mod.rs` are `crate::a::b`. The library's name is the
//! `[lib] name` or `[package] name` of the package's `Cargo.toml` (`-` read
//! as `_`) when `plan` was given it, else the package directory's name; for
//! a package at the repository root without a `Cargo.toml` it is unknown,
//! and a path through an unknown crate name that would otherwise match is
//! refused rather than guessed.
//!
//! The scanner is conservative: a file that binds the function's local name
//! to anything else anywhere (a `let`, a parameter, a closure parameter, a
//! nested `fn`, a `static`, another `use`) is refused, as is a rename onto a
//! name the file already mentions. `use` declarations inside function bodies
//! count for their whole enclosing module.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use tree_sitter::Node;

use super::scan::{List, ListItem, Scan, ScanError, Target};

pub(super) fn scan(path: &str, src: &str, target: &Target) -> Result<Option<Scan>, ScanError> {
    let is_def = path == target.def_path;
    let (Some(def), Some(here)) = (locate(target.def_path), locate(path)) else {
        return Ok(None);
    };
    let same_root = def.root == here.root;
    let same_unit = same_root && def.unit == here.unit;
    if !(is_def || same_unit || (same_root && def.lib)) {
        return Ok(None);
    }
    // Every file in scope spells the name somewhere, or re-exports it with
    // a glob (`pub use util::*;`); skip the parse otherwise.
    if !src.contains(target.name) && !src.contains('*') {
        return Ok(None);
    }
    let lang = crate::Language::from_name("rust").ok_or(ScanError::Parse)?;
    let parsed = crate::parse::parse_with_tree(lang, src).map_err(|_| ScanError::Parse)?;
    let crate_name = def.crate_name(target.project);
    // Another crate of the package has its own module tree: its root is a
    // segment no Rust path can spell, so `m` there is never the library's.
    let krate: Vec<String> = if same_unit {
        Vec::new()
    } else {
        vec![here.unit.clone()]
    };
    let in_krate = |module: &[String]| [krate.as_slice(), module].concat();
    let ext = if same_root && def.lib {
        crate_name.as_deref()
    } else {
        None
    };
    let mut s = Scanner {
        src,
        target,
        is_def,
        ext,
        ext_unknown: same_root && def.lib && !same_unit && crate_name.is_none(),
        def_mods: std::iter::once(def.module.clone())
            .chain(
                target
                    .via
                    .iter()
                    .filter_map(|v| locate(v))
                    .filter(|v| v.root == def.root)
                    .filter_map(|v| {
                        if v.unit == def.unit {
                            Some(v.module)
                        } else {
                            (v.unit == here.unit).then(|| in_krate(&v.module))
                        }
                    }),
            )
            .collect(),
        private_mods: Vec::new(),
        scopes: vec![Scope {
            module: in_krate(&here.module),
            ..Scope::default()
        }],
        krate,
        scope_of: HashMap::new(),
        uses: Vec::new(),
        aliases: HashSet::new(),
        occs: Vec::new(),
        defs: Vec::new(),
    };
    let root = parsed.tree.root_node();
    s.collect_scopes(root);
    s.collect_importing_modules();
    s.collect_occurrences(root);
    s.finish()
}

/// Where a file sits in its package.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Loc {
    /// The package directory (`crates/yonk-core`, `""` at the repo root).
    root: String,
    /// The crate within the package: `""` for the library (and
    /// `src/main.rs`), `bin/x`, `tests/x`, `benches/x`, `examples/x`, or
    /// `file:<path>` for a file outside any known layout.
    unit: String,
    /// The unit is the library, which other units reach by its name.
    lib: bool,
    /// The file's module within its crate (`["a", "b"]` for `crate::a::b`).
    module: Vec<String>,
}

impl Loc {
    /// The library's crate name: from the package's `Cargo.toml` when plan
    /// saw it (`[lib] name`, else `[package] name`), else the package
    /// directory's name.
    fn crate_name(&self, project: &super::project::Project) -> Option<String> {
        if let Some(known) = project.crate_name(&self.root) {
            return known.map(str::to_string);
        }
        let last = self.root.rsplit('/').next().filter(|s| !s.is_empty())?;
        Some(last.replace('-', "_"))
    }
}

/// The module path of the `.rs` file at `parts` (relative to its crate's
/// source directory, without the extension): `mod.rs` names its directory,
/// a top-level `lib`/`main` the crate root.
fn module_of(parts: &[&str]) -> Vec<String> {
    let Some((last, dirs)) = parts.split_last() else {
        return Vec::new();
    };
    let mut out: Vec<String> = dirs.iter().map(|s| s.to_string()).collect();
    if !(*last == "mod" || (dirs.is_empty() && (*last == "lib" || *last == "main"))) {
        out.push(last.to_string());
    }
    out
}

fn locate(path: &str) -> Option<Loc> {
    let stem = path.strip_suffix(".rs")?;
    let segs: Vec<&str> = stem.split('/').collect();
    let n = segs.len();
    if let Some(i) = segs.iter().position(|s| *s == "src").filter(|&i| i + 1 < n) {
        let root = segs[..i].join("/");
        let rest = &segs[i + 1..];
        if rest[0] == "bin" && rest.len() >= 2 {
            return Some(Loc {
                root,
                unit: format!("bin/{}", rest[1]),
                lib: false,
                module: sub_module(&rest[2..]),
            });
        }
        return Some(Loc {
            root,
            unit: String::new(),
            lib: true,
            module: module_of(rest),
        });
    }
    if let Some(i) = segs
        .iter()
        .rposition(|s| matches!(*s, "tests" | "benches" | "examples"))
        .filter(|&i| i + 1 < n)
    {
        return Some(Loc {
            root: segs[..i].join("/"),
            unit: format!("{}/{}", segs[i], segs[i + 1]),
            lib: false,
            module: sub_module(&segs[i + 2..]),
        });
    }
    Some(Loc {
        root: super::scan::dir_of(path).to_string(),
        unit: format!("file:{path}"),
        lib: false,
        module: Vec::new(),
    })
}

/// The module of a file inside a multi-file binary, test or example
/// (`tests/x/main.rs` is its root, `tests/x/a.rs` is `crate::a`).
fn sub_module(parts: &[&str]) -> Vec<String> {
    if parts == ["main"] {
        Vec::new()
    } else {
        module_of(parts)
    }
}

/// A module scope of the file: the file's own module or an inline
/// `mod x { .. }` inside it.
#[derive(Debug, Default)]
struct Scope {
    module: Vec<String>,
    /// Modules declared here (`mod x;`, `mod x { .. }`).
    mods: HashSet<String>,
    /// One of them is in its own file (`mod x;`).
    child_file: bool,
    /// The target's module is glob-imported here.
    glob: bool,
    /// A crate whose name is unknown is glob-imported here (the library of
    /// a root package, maybe).
    glob_unknown: bool,
    /// Local names bound to the target by a `use` here.
    bound: HashSet<String>,
}

/// One leaf of a `use` tree.
#[derive(Debug)]
struct UseLeaf {
    scope: usize,
    /// The full path, last segment included (`["crate", "m", "foo"]`).
    path: Vec<String>,
    /// The name bound locally; `None` for a glob or `as _`.
    local: Option<String>,
    /// The last segment's span (absent for `self` leaves).
    last: Option<Range<usize>>,
    glob: bool,
    /// Declared `pub` (any visibility): a re-export.
    public: bool,
    /// Outside any function body, so the module itself has the name.
    item: bool,
    /// Written with `as`.
    renamed: bool,
    at: usize,
}

/// What a path resolves to.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Res {
    /// A module path in the target's crate.
    Ours(Vec<String>),
    /// Through a crate whose name is unknown: the segments after it.
    Unknown(Vec<String>),
    Other,
}

/// How an identifier is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ctx<'t> {
    /// The target's definition.
    Def,
    /// Binds the name to something else.
    Binding,
    /// The callee of a call; the node is its `arguments`.
    Call(Node<'t>),
    /// Any other expression use.
    Value,
    /// `S { foo }`: the name is also a field name.
    Shorthand,
    /// A token of a macro's input.
    Macro,
    /// `foo: ..` or `foo = ..` inside a macro: maybe a field name.
    MacroField,
    /// A different namespace or a declaration that can't clash (a method,
    /// a label, a macro name, a module name).
    Ignore,
    /// A module name: no clash with the function, but a new name equal to
    /// it is refused.
    ModName,
}

/// An identifier spelled like the target, one of its aliases or the new
/// name.
#[derive(Debug)]
struct Occ<'t> {
    range: Range<usize>,
    text: String,
    scope: usize,
    ctx: Ctx<'t>,
    /// Reached through a path that resolves to the target's module.
    qualified: bool,
}

struct Scanner<'a, 't> {
    src: &'a str,
    target: &'a Target<'a>,
    is_def: bool,
    /// The module path of this file's crate root: empty in the target's
    /// crate.
    krate: Vec<String>,
    ext: Option<&'a str>,
    ext_unknown: bool,
    /// The target's module, then the modules of the same crate that
    /// re-export it under its name (`pub use a::foo;`).
    def_mods: Vec<Vec<String>>,
    /// Modules of this file that import the target privately under its name:
    /// only they and their descendants reach it through them.
    private_mods: Vec<Vec<String>>,
    scopes: Vec<Scope>,
    /// Inline module body node id -> scope.
    scope_of: HashMap<usize, usize>,
    uses: Vec<UseLeaf>,
    /// Local names of `use` leaves whose last segment is the target's name
    /// under another name (`foo as f`).
    aliases: HashSet<String>,
    occs: Vec<Occ<'t>>,
    /// Module-level definitions of the target in the defining file.
    defs: Vec<Node<'t>>,
}

impl<'a, 't> Scanner<'a, 't> {
    fn text(&self, n: Node) -> &'a str {
        self.src.get(n.byte_range()).unwrap_or("")
    }

    /// Pass 1: inline modules, `mod` declarations and `use` trees.
    fn collect_scopes(&mut self, root: Node<'t>) {
        let mut stack = vec![(root, 0usize, true)];
        while let Some((node, scope, item)) = stack.pop() {
            match node.kind() {
                "use_declaration" => {
                    if let Some(arg) = node.child_by_field_name("argument") {
                        let first = self.uses.len();
                        self.use_tree(arg, Vec::new(), scope);
                        let mut c = node.walk();
                        let public = node
                            .children(&mut c)
                            .any(|k| k.kind() == "visibility_modifier");
                        for leaf in &mut self.uses[first..] {
                            leaf.public = public;
                            leaf.item = item;
                        }
                    }
                    continue;
                }
                "mod_item" => {
                    let name = node
                        .child_by_field_name("name")
                        .map(|n| self.text(n).to_string());
                    if let Some(name) = &name {
                        self.scopes[scope].mods.insert(name.clone());
                    }
                    if node.child_by_field_name("body").is_none() {
                        self.scopes[scope].child_file = true;
                    }
                    if let (Some(body), Some(name)) = (node.child_by_field_name("body"), name) {
                        let mut module = self.scopes[scope].module.clone();
                        module.push(name);
                        self.scopes.push(Scope {
                            module,
                            ..Scope::default()
                        });
                        let idx = self.scopes.len() - 1;
                        self.scope_of.insert(body.id(), idx);
                        stack.push((body, idx, item));
                    }
                    continue;
                }
                "attribute_item" | "inner_attribute_item" | "line_comment" | "block_comment" => {
                    continue
                }
                _ => {}
            }
            let item = item && node.kind() != "block";
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                stack.push((child, scope, item));
            }
        }
        for leaf in &self.uses {
            if leaf.path.last().map(String::as_str) == Some(self.target.name) {
                if let Some(local) = &leaf.local {
                    if local != self.target.name {
                        self.aliases.insert(local.clone());
                    }
                }
            }
        }
    }

    /// Whether `module`, named from `scope`, has the target under its name.
    fn has_target(&self, scope: usize, module: &[String]) -> bool {
        self.def_mods.iter().any(|m| m == module)
            || (self.private_mods.iter().any(|m| m == module)
                && self.scopes[scope].module.starts_with(module))
    }

    /// Whether `leaf` brings the target into its module under its own name.
    fn imports_target(&self, leaf: &UseLeaf) -> bool {
        let module = if leaf.glob {
            leaf.path.as_slice()
        } else {
            match leaf.path.split_last() {
                Some((last, prefix))
                    if last == self.target.name
                        && leaf.last.is_some()
                        && leaf.local.as_deref() == Some(self.target.name) =>
                {
                    prefix
                }
                _ => return false,
            }
        };
        matches!(self.resolve(leaf.scope, module), Res::Ours(m) if self.has_target(leaf.scope, &m))
    }

    /// The modules of this file that import the target, so `self::foo`,
    /// `super::foo` and `use super::*` find it there. Each may be reached
    /// through another, so repeat until no more turn up.
    fn collect_importing_modules(&mut self) {
        loop {
            let found = self.uses.iter().find_map(|leaf| {
                let module = &self.scopes[leaf.scope].module;
                let known = self.def_mods.contains(module)
                    || (!leaf.public && self.private_mods.contains(module));
                (leaf.item && !known && self.imports_target(leaf))
                    .then(|| (leaf.public, module.clone()))
            });
            match found {
                Some((true, module)) => self.def_mods.push(module),
                Some((false, module)) => self.private_mods.push(module),
                None => break,
            }
        }
    }

    /// Whether files below `scope`'s module exist (`mod x;` in it or in an
    /// inline module inside it).
    fn has_child_files(&self, scope: usize) -> bool {
        let module = &self.scopes[scope].module;
        self.scopes
            .iter()
            .any(|s| s.child_file && s.module.starts_with(module))
    }

    /// Path segments of a path node, with the last segment's span. `None`
    /// for paths through generic or qualified types.
    fn segs(&self, node: Node) -> Option<(Vec<String>, Range<usize>)> {
        match node.kind() {
            "identifier" | "crate" | "self" | "super" => {
                Some((vec![self.text(node).to_string()], node.byte_range()))
            }
            "scoped_identifier" => {
                let mut out = match node.child_by_field_name("path") {
                    Some(p) => self.segs(p)?.0,
                    None => vec![String::new()],
                };
                let name = node.child_by_field_name("name")?;
                out.push(self.text(name).to_string());
                Some((out, name.byte_range()))
            }
            _ => None,
        }
    }

    fn use_tree(&mut self, node: Node, prefix: Vec<String>, scope: usize) {
        let at = node.start_byte();
        match node.kind() {
            "use_list" => {
                let mut cursor = node.walk();
                let kids: Vec<Node> = node.named_children(&mut cursor).collect();
                for child in kids {
                    self.use_tree(child, prefix.clone(), scope);
                }
            }
            "scoped_use_list" => {
                let mut path = prefix;
                match node.child_by_field_name("path") {
                    Some(p) => match self.segs(p) {
                        Some((s, _)) => path.extend(s),
                        None => return,
                    },
                    None => path.push(String::new()),
                }
                if let Some(list) = node.child_by_field_name("list") {
                    self.use_tree(list, path, scope);
                }
            }
            "use_wildcard" => {
                let mut path = prefix;
                let mut cursor = node.walk();
                let inner = node.named_children(&mut cursor).next();
                if let Some(p) = inner {
                    match self.segs(p) {
                        Some((s, _)) => path.extend(s),
                        None => return,
                    }
                }
                self.uses.push(UseLeaf {
                    scope,
                    path,
                    local: None,
                    last: None,
                    glob: true,
                    public: false,
                    item: false,
                    renamed: false,
                    at,
                });
            }
            "use_as_clause" => {
                let Some((s, last)) = node.child_by_field_name("path").and_then(|p| self.segs(p))
                else {
                    return;
                };
                let alias = node
                    .child_by_field_name("alias")
                    .map(|a| self.text(a).to_string());
                self.push_leaf(scope, prefix, s, last, alias, at);
            }
            "identifier" | "crate" | "self" | "super" | "scoped_identifier" => {
                if let Some((s, last)) = self.segs(node) {
                    self.push_leaf(scope, prefix, s, last, None, at);
                }
            }
            _ => {}
        }
    }

    fn push_leaf(
        &mut self,
        scope: usize,
        prefix: Vec<String>,
        segs: Vec<String>,
        last: Range<usize>,
        alias: Option<String>,
        at: usize,
    ) {
        let mut path = prefix;
        path.extend(segs);
        let mut last = Some(last);
        if path.last().map(String::as_str) == Some("self") && path.len() > 1 {
            path.pop();
            last = None;
        }
        let renamed = alias.is_some();
        let local = match alias {
            Some(a) if a == "_" => None,
            Some(a) => Some(a),
            None => path.last().cloned(),
        };
        self.uses.push(UseLeaf {
            scope,
            path,
            local,
            last,
            glob: false,
            public: false,
            item: false,
            renamed,
            at,
        });
    }

    /// Resolve the module path `segs` as written in `scope`.
    fn resolve(&self, scope: usize, segs: &[String]) -> Res {
        self.resolve_at(scope, segs, true, 0)
    }

    /// `segs` through the glob imports of `scope` (`use super::*;` brings in
    /// `m` of `m::foo`), and the globs of the modules of this file those
    /// name. Each scope is visited once, and the globs' own paths are
    /// resolved without globs, so this stays linear.
    fn resolve_through_globs(&self, scope: usize, segs: &[String], depth: u8) -> Option<Res> {
        let mut scopes = vec![scope];
        let mut next = 0;
        while let Some(&from) = scopes.get(next) {
            next += 1;
            for leaf in self.uses.iter().filter(|u| u.glob && u.scope == from) {
                let Res::Ours(module) = self.resolve_at(from, &leaf.path, false, depth + 1) else {
                    continue;
                };
                if let Some(i) = self.scopes.iter().position(|s| s.module == module) {
                    if !scopes.contains(&i) {
                        scopes.push(i);
                        if let Res::Ours(m) = self.resolve_at(i, segs, false, depth + 1) {
                            return Some(Res::Ours(m));
                        }
                    }
                } else {
                    // Another file: only its path says what it declares.
                    let full = [module.as_slice(), segs].concat();
                    if self.has_target(scope, &full) {
                        return Some(Res::Ours(full));
                    }
                }
            }
        }
        None
    }

    fn resolve_at(&self, scope: usize, segs: &[String], globs: bool, depth: u8) -> Res {
        if depth > 16 {
            return Res::Other;
        }
        let Some((first, rest)) = segs.split_first() else {
            return Res::Other;
        };
        let here = &self.scopes[scope];
        let mut rest = rest;
        let mut base = match first.as_str() {
            "crate" => self.krate.clone(),
            "self" => here.module.clone(),
            "super" => {
                let mut m = here.module.clone();
                if m == self.krate || m.pop().is_none() {
                    return Res::Other;
                }
                m
            }
            "" => {
                // `::name::..`: an extern crate.
                let Some((name, r)) = rest.split_first() else {
                    return Res::Other;
                };
                rest = r;
                if Some(name.as_str()) == self.ext {
                    Vec::new()
                } else if self.ext_unknown {
                    return Res::Unknown(rest.to_vec());
                } else {
                    return Res::Other;
                }
            }
            s => {
                if here.mods.contains(s) {
                    let mut m = here.module.clone();
                    m.push(s.to_string());
                    m
                } else if let Some(leaf) = self
                    .uses
                    .iter()
                    .find(|u| u.scope == scope && !u.glob && u.local.as_deref() == Some(s))
                {
                    match self.resolve_at(leaf.scope, &leaf.path, globs, depth + 1) {
                        Res::Ours(p) => p,
                        Res::Unknown(mut p) => {
                            p.extend(rest.iter().cloned());
                            return Res::Unknown(p);
                        }
                        Res::Other => return Res::Other,
                    }
                } else if let Some(res) = globs
                    .then(|| self.resolve_through_globs(scope, segs, depth))
                    .flatten()
                {
                    return res;
                } else if Some(s) == self.ext {
                    Vec::new()
                } else if self.ext_unknown {
                    return Res::Unknown(rest.to_vec());
                } else {
                    return Res::Other;
                }
            }
        };
        for seg in rest {
            match seg.as_str() {
                "super" => {
                    if base == self.krate || base.pop().is_none() {
                        return Res::Other;
                    }
                }
                "self" => {}
                "crate" | "" => return Res::Other,
                s => base.push(s.to_string()),
            }
        }
        Res::Ours(base)
    }

    /// Pass 2: every identifier spelled like the target, an alias or the
    /// new name, with how it is used.
    fn collect_occurrences(&mut self, root: Node<'t>) {
        let mut stack = vec![(root, 0usize)];
        while let Some((node, scope)) = stack.pop() {
            let scope = self.scope_of.get(&node.id()).copied().unwrap_or(scope);
            match node.kind() {
                "use_declaration" | "attribute_item" | "inner_attribute_item" => continue,
                "line_comment" | "block_comment" | "string_literal" | "raw_string_literal" => {
                    continue
                }
                "scoped_identifier" => {
                    self.qualified(node, scope);
                    continue;
                }
                "identifier" => {
                    self.identifier(node, scope);
                    continue;
                }
                // `S { foo }` as a pattern binds `foo`.
                "shorthand_field_identifier" => {
                    let t = self.text(node);
                    if self.interesting(t) {
                        self.occs.push(Occ {
                            range: node.byte_range(),
                            text: t.to_string(),
                            scope,
                            ctx: Ctx::Binding,
                            qualified: false,
                        });
                    }
                    continue;
                }
                "type_identifier" => {
                    if Some(self.text(node)) == self.target.new_name {
                        self.occs.push(Occ {
                            range: node.byte_range(),
                            text: self.text(node).to_string(),
                            scope,
                            ctx: Ctx::Binding,
                            qualified: false,
                        });
                    }
                    continue;
                }
                _ => {}
            }
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                stack.push((child, scope));
            }
        }
    }

    fn interesting(&self, t: &str) -> bool {
        t == self.target.name || Some(t) == self.target.new_name || self.aliases.contains(t)
    }

    /// `a::b::name`: a qualified reference when the path resolves to the
    /// target's module.
    fn qualified(&mut self, node: Node<'t>, scope: usize) {
        let Some(name) = node.child_by_field_name("name") else {
            return;
        };
        if self.text(name) != self.target.name {
            return;
        }
        let Some(path) = node.child_by_field_name("path") else {
            return;
        };
        let Some((segs, _)) = self.segs(path) else {
            return;
        };
        let (ours, unknown) = match self.resolve(scope, &segs) {
            Res::Ours(m) => (self.has_target(scope, &m), false),
            Res::Unknown(m) => (self.def_mods.contains(&m), true),
            Res::Other => (false, false),
        };
        if !ours {
            return;
        }
        // An empty text marks a path through an unknown crate name,
        // refused in `finish`.
        self.occs.push(Occ {
            range: name.byte_range(),
            text: if unknown {
                String::new()
            } else {
                self.target.name.to_string()
            },
            scope,
            ctx: if unknown { Ctx::Ignore } else { expr_ctx(node) },
            qualified: !unknown,
        });
    }

    fn identifier(&mut self, node: Node<'t>, scope: usize) {
        let t = self.text(node);
        if !self.interesting(t) {
            return;
        }
        let Some(parent) = node.parent() else {
            return;
        };
        let is = |field: &str| {
            parent
                .child_by_field_name(field)
                .is_some_and(|c| c.id() == node.id())
        };
        let ctx = match parent.kind() {
            "function_item" if is("name") => {
                let in_member = parent.parent().is_some_and(|p| {
                    p.kind() == "declaration_list"
                        && p.parent()
                            .is_some_and(|g| matches!(g.kind(), "impl_item" | "trait_item"))
                });
                if in_member {
                    Ctx::Ignore
                } else if self.is_def
                    && scope == 0
                    && t == self.target.name
                    && parent.parent().is_some_and(|p| p.kind() == "source_file")
                {
                    self.defs.push(parent);
                    Ctx::Def
                } else {
                    Ctx::Binding
                }
            }
            "function_signature_item" if is("name") => {
                let in_trait = parent.parent().is_some_and(|p| {
                    p.kind() == "declaration_list"
                        && p.parent().is_some_and(|g| g.kind() == "trait_item")
                });
                if in_trait {
                    Ctx::Ignore
                } else {
                    Ctx::Binding
                }
            }
            "let_declaration" | "parameter" | "for_expression" | "let_condition"
            | "variadic_parameter" | "field_pattern"
                if is("pattern") =>
            {
                Ctx::Binding
            }
            "const_item" | "static_item" | "const_parameter" if is("name") => Ctx::Binding,
            "match_pattern" if !is("condition") => Ctx::Binding,
            "closure_parameters"
            | "captured_pattern"
            | "generic_pattern"
            | "mut_pattern"
            | "or_pattern"
            | "range_pattern"
            | "ref_pattern"
            | "reference_pattern"
            | "slice_pattern"
            | "tuple_pattern"
            | "tuple_struct_pattern"
            | "extern_crate_declaration" => Ctx::Binding,
            "mod_item" => Ctx::ModName,
            "enum_variant" if is("name") => Ctx::Ignore,
            "macro_definition"
            | "macro_invocation"
            | "label"
            | "lifetime"
            | "scoped_type_identifier"
            | "generic_type"
            | "visibility_modifier"
            | "token_tree_pattern"
            | "token_repetition_pattern" => Ctx::Ignore,
            "token_tree" | "token_repetition" => match self.macro_token(node, scope) {
                Some(ctx) => ctx,
                None => return,
            },
            _ => expr_ctx(node),
        };
        self.occs.push(Occ {
            range: node.byte_range(),
            text: t.to_string(),
            scope,
            ctx,
            qualified: false,
        });
    }

    /// An identifier token in a macro's input. `None` when it is the last
    /// segment of a path that is not the target's (or a method or field
    /// after `.`): nothing to rename and nothing bound.
    fn macro_token(&mut self, node: Node<'t>, scope: usize) -> Option<Ctx<'t>> {
        let prev = node.prev_sibling();
        let next = node.next_sibling();
        let prev_text = prev.map(|p| self.text(p)).unwrap_or("");
        let next_text = next.map(|n| self.text(n)).unwrap_or("");
        if next_text == "!" {
            return Some(Ctx::Ignore);
        }
        if next_text == "::" {
            // `foo::bar` names a module or type; `foo::<u8>()` the function.
            let after = next.and_then(|n| n.next_sibling());
            if after.map(|n| self.text(n)) != Some("<") {
                return Some(Ctx::Ignore);
            }
        }
        match prev_text {
            "." => return None,
            "::" => {
                // Gather `a::b::` before the token.
                let mut segs = Vec::new();
                let mut cur = prev;
                while let Some(colons) = cur.filter(|c| self.text(*c) == "::") {
                    match colons.prev_sibling() {
                        Some(seg)
                            if matches!(seg.kind(), "identifier" | "crate" | "self" | "super")
                                || matches!(self.text(seg), "crate" | "self" | "super") =>
                        {
                            segs.push(self.text(seg).to_string());
                            cur = seg.prev_sibling();
                        }
                        Some(seg) if self.text(seg) == "$crate" => {
                            segs.push("crate".to_string());
                            break;
                        }
                        _ => {
                            segs.push(String::new());
                            break;
                        }
                    }
                }
                segs.reverse();
                if self.text(node) != self.target.name {
                    return None;
                }
                let (ours, unknown) = match self.resolve(scope, &segs) {
                    Res::Ours(m) => (self.has_target(scope, &m), false),
                    Res::Unknown(m) => (self.def_mods.contains(&m), true),
                    Res::Other => (false, false),
                };
                if !ours {
                    return None;
                }
                self.occs.push(Occ {
                    range: node.byte_range(),
                    text: if unknown {
                        String::new()
                    } else {
                        self.target.name.to_string()
                    },
                    scope,
                    ctx: if unknown { Ctx::Ignore } else { Ctx::Macro },
                    qualified: !unknown,
                });
                return None;
            }
            "let" | "fn" | "mut" | "ref" | "static" | "const" | "struct" | "enum" | "mod"
            | "as" | "@" | "#" | "$" => return Some(Ctx::Binding),
            // A closure's parameters, or an operand of `|`: can't tell.
            "|" if !next_text.starts_with('(') && next_text != "::" => return Some(Ctx::Binding),
            _ if next_text == "|" => return Some(Ctx::Binding),
            _ => {}
        }
        // `foo: 1` (a field) or `foo = 1` (a format argument).
        if matches!(next_text, ":" | "=") {
            return Some(Ctx::MacroField);
        }
        Some(Ctx::Macro)
    }

    fn finish(mut self) -> Result<Option<Scan>, ScanError> {
        let name = self.target.name;
        let mut names: Vec<Range<usize>> = Vec::new();
        let mut in_scope = self.is_def;
        // A file-level import that other files can reach the target through.
        let mut reexports = false;
        // `use` leaves.
        let mut shadows: Vec<(usize, String, usize)> = Vec::new(); // (scope, local, at)
        let mut collisions: Vec<usize> = Vec::new();
        // Bare names are renamed in this file, so it will bind the new name.
        let mut bare_renamed = false;
        for i in 0..self.uses.len() {
            let leaf = &self.uses[i];
            // Other files reach what a `pub use` imports, and child files
            // what a private one does.
            if (leaf.public || (leaf.item && self.has_child_files(leaf.scope)))
                && self.imports_target(leaf)
            {
                if leaf.scope != 0 {
                    return Err(ScanError::Unsupported(
                        leaf.at,
                        "imports the function into an inline module other files can use; rewrite by hand",
                    ));
                }
                reexports = !self.is_def;
            }
            if leaf.glob {
                match self.resolve(leaf.scope, &leaf.path) {
                    Res::Ours(m) if self.has_target(leaf.scope, &m) => {
                        self.scopes[leaf.scope].glob = true;
                        in_scope = true;
                        // The module will have the new name too.
                        bare_renamed = true;
                    }
                    Res::Unknown(m) if self.def_mods.contains(&m) => {
                        self.scopes[leaf.scope].glob_unknown = true;
                    }
                    _ => {}
                }
                continue;
            }
            let Some((last, prefix)) = leaf.path.split_last() else {
                continue;
            };
            // The module itself imported (`use crate::a::b;`).
            if let Res::Ours(m) = self.resolve(leaf.scope, &leaf.path) {
                if self.has_target(leaf.scope, &m) {
                    in_scope = true;
                }
            }
            let res = if prefix.is_empty() {
                Res::Other
            } else {
                self.resolve(leaf.scope, prefix)
            };
            let targets = last == name && leaf.last.is_some();
            match res {
                Res::Ours(m) if targets && self.has_target(leaf.scope, &m) => {
                    in_scope = true;
                    if leaf.public
                        && leaf.scope == 0
                        && !self.is_def
                        && self.target.signature
                        && leaf.local.as_deref() != Some(name)
                    {
                        return Err(ScanError::Unsupported(
                            leaf.at,
                            "re-exports the function under another name; callers using that name can't be found",
                        ));
                    }
                    if leaf.renamed && !self.target.signature {
                        if leaf.local.as_deref() == Some(name) {
                            return Err(ScanError::Unsupported(
                                leaf.at,
                                "imports the function `as` its own name; drop the alias first",
                            ));
                        }
                        if leaf.local.as_deref() == self.target.new_name {
                            return Err(ScanError::Collision(leaf.at));
                        }
                    }
                    if let Some(r) = &leaf.last {
                        names.push(r.clone());
                    }
                    if let Some(local) = &leaf.local {
                        self.scopes[leaf.scope].bound.insert(local.clone());
                        if local == name {
                            // The file will bind the new name.
                            bare_renamed = true;
                        }
                    }
                }
                Res::Unknown(m) if targets && self.def_mods.contains(&m) => {
                    return Err(ScanError::Unsupported(
                        leaf.at,
                        "imports the function through a crate name yonk can't resolve; rewrite by hand",
                    ));
                }
                _ => {
                    if let Some(local) = &leaf.local {
                        if local == name || self.aliases.contains(local) {
                            shadows.push((leaf.scope, local.clone(), leaf.at));
                        }
                        if Some(local.as_str()) == self.target.new_name {
                            collisions.push(leaf.at);
                        }
                    }
                }
            }
        }
        // Which local names denote the target in each scope.
        let bound = |scopes: &[Scope], scope: usize, local: &str, is_def: bool| -> bool {
            let s = &scopes[scope];
            s.bound.contains(local) || (local == name && ((is_def && scope == 0) || s.glob))
        };
        let any_bound = |scopes: &[Scope], local: &str, is_def: bool| -> bool {
            (0..scopes.len()).any(|i| bound(scopes, i, local, is_def))
        };
        let mut calls: Vec<List> = Vec::new();
        let mut shadowed: Option<usize> = None;
        let mut unsupported: Option<(usize, &'static str)> = None;
        let mut note = |slot: &mut Option<(usize, &'static str)>, at: usize, why: &'static str| {
            if slot.map_or(true, |(a, _)| at < a) {
                *slot = Some((at, why));
            }
        };
        let occs = std::mem::take(&mut self.occs);
        for o in &occs {
            let at = o.range.start;
            if o.text.is_empty() {
                // A path through a crate whose name is unknown.
                note(
                    &mut unsupported,
                    at,
                    "refers to the function through a crate name yonk can't resolve; rewrite by hand",
                );
                continue;
            }
            if Some(o.text.as_str()) == self.target.new_name && !o.qualified {
                if !matches!(o.ctx, Ctx::Ignore) {
                    collisions.push(at);
                }
                continue;
            }
            if o.qualified {
                in_scope = true;
                self.reference(o, &mut names, &mut calls, &mut unsupported, &mut note)?;
                continue;
            }
            let local = o.text.as_str();
            let is_alias = local != name;
            match o.ctx {
                Ctx::Def => {
                    names.push(o.range.clone());
                    bare_renamed = true;
                }
                Ctx::Ignore | Ctx::ModName => {}
                Ctx::Binding => shadows.push((o.scope, local.to_string(), at)),
                _ => {
                    if bound(&self.scopes, o.scope, local, self.is_def) {
                        if !is_alias {
                            bare_renamed = true;
                        }
                        self.reference(o, &mut names, &mut calls, &mut unsupported, &mut note)?;
                    } else if !is_alias && self.scopes[o.scope].glob_unknown {
                        note(
                            &mut unsupported,
                            at,
                            "may refer to the function through a crate name yonk can't resolve; rewrite by hand",
                        );
                    } else if (!is_alias || self.target.signature)
                        && any_bound(&self.scopes, local, self.is_def)
                    {
                        // Bound to the target elsewhere in the file but not
                        // here: it means something else in this module.
                        shadowed.get_or_insert(at);
                    }
                }
            }
        }
        if self.is_def {
            match self.defs.len() {
                0 => return Ok(None),
                1 => {}
                _ => return Err(ScanError::NoDefinition),
            }
        }
        for (_, local, at) in &shadows {
            let counts = if local == name {
                any_bound(&self.scopes, local, self.is_def)
            } else {
                // An alias's uses are only rewritten for a signature change.
                self.target.signature && any_bound(&self.scopes, local, self.is_def)
            };
            if counts {
                shadowed = Some(shadowed.map_or(*at, |s: usize| s.min(*at)));
            }
        }
        if let Some(at) = shadowed {
            return Err(ScanError::Shadowed(at));
        }
        if self.target.new_name.is_some() && bare_renamed {
            if let Some(&at) = collisions.iter().min() {
                return Err(ScanError::Collision(at));
            }
        }
        if let Some((at, why)) = unsupported {
            return Err(ScanError::Unsupported(at, why));
        }
        if !in_scope && names.is_empty() && calls.is_empty() {
            return Ok(None);
        }
        let params = match self.defs.first() {
            Some(def) => Some(
                def.child_by_field_name("parameters")
                    .and_then(|p| list(p, self.src))
                    .ok_or(ScanError::NoDefinition)?,
            ),
            None => None,
        };
        names.sort_by_key(|r| (r.start, r.end));
        names.dedup();
        calls.sort_by_key(|c| c.inner.start);
        calls.dedup();
        Ok(Some(Scan {
            names,
            params,
            calls,
            reexports,
        }))
    }

    /// Record a reference bound to the target.
    fn reference(
        &self,
        o: &Occ<'t>,
        names: &mut Vec<Range<usize>>,
        calls: &mut Vec<List>,
        unsupported: &mut Option<(usize, &'static str)>,
        note: &mut impl FnMut(&mut Option<(usize, &'static str)>, usize, &'static str),
    ) -> Result<(), ScanError> {
        let at = o.range.start;
        let is_alias = o.text != self.target.name;
        if self.target.signature {
            match o.ctx {
                Ctx::Call(args) => calls.push(list(args, self.src).ok_or(ScanError::Parse)?),
                Ctx::Macro | Ctx::MacroField => {
                    note(unsupported, at, "used inside a macro; rewrite by hand")
                }
                _ => note(
                    unsupported,
                    at,
                    "used as a value, not called; its callers can't be rewritten",
                ),
            }
        } else {
            match o.ctx {
                Ctx::Shorthand => note(
                    unsupported,
                    at,
                    "used as a struct field shorthand; rename it by hand",
                ),
                Ctx::MacroField => note(
                    unsupported,
                    at,
                    "may be a field or argument name inside a macro; rename it by hand",
                ),
                _ if is_alias => {}
                _ => names.push(o.range.clone()),
            }
        }
        Ok(())
    }
}

/// How an expression `node` (an identifier or a path) is used.
fn expr_ctx(node: Node<'_>) -> Ctx<'_> {
    let Some(parent) = node.parent() else {
        return Ctx::Value;
    };
    let is = |p: Node, field: &str, n: Node| {
        p.child_by_field_name(field)
            .is_some_and(|c| c.id() == n.id())
    };
    match parent.kind() {
        "call_expression" if is(parent, "function", node) => {
            match parent.child_by_field_name("arguments") {
                Some(args) => Ctx::Call(args),
                None => Ctx::Value,
            }
        }
        "generic_function" if is(parent, "function", node) => match parent.parent() {
            Some(gp) if gp.kind() == "call_expression" && is(gp, "function", parent) => {
                match gp.child_by_field_name("arguments") {
                    Some(args) => Ctx::Call(args),
                    None => Ctx::Value,
                }
            }
            _ => Ctx::Value,
        },
        "shorthand_field_initializer" => Ctx::Shorthand,
        _ => Ctx::Value,
    }
}

/// The parenthesised list of a `parameters` or `arguments` node.
fn list(node: Node, src: &str) -> Option<List> {
    let mut open = None;
    let mut close = None;
    let mut items = Vec::new();
    let mut pending: Option<usize> = None;
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "(" if open.is_none() => open = Some(child.end_byte()),
            ")" => close = Some(child.start_byte()),
            "," | "line_comment" | "block_comment" => {}
            "attribute_item" => {
                pending.get_or_insert(child.start_byte());
            }
            _ if child.is_named() => {
                let name = (child.kind() == "parameter")
                    .then(|| child.child_by_field_name("pattern"))
                    .flatten()
                    .filter(|p| p.kind() == "identifier")
                    .and_then(|p| src.get(p.byte_range()))
                    .map(str::to_string);
                items.push(ListItem {
                    range: pending.take().unwrap_or(child.start_byte())..child.end_byte(),
                    name,
                    spread: child.kind() == "variadic_parameter",
                });
            }
            _ => {}
        }
    }
    Some(List {
        inner: open?..close?,
        items,
    })
}

#[cfg(test)]
#[path = "rust_tests.rs"]
mod tests;
