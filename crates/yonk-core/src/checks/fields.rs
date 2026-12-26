//! Check 5, [`FindingKind::MissingField`]: one side changed the fields of a
//! struct (added a required field, or removed one), the other side added a
//! struct literal of that type written for the old fields, and the merge
//! kept it. Git merges this cleanly, and so does an entity merge (the struct
//! and the literal are different entities, often in different files), but
//! the result does not compile: Rust `E0063` (missing field) or `E0560`
//! (no such field), TypeScript `TS2741` / `TS2353`, Go "too few values" or
//! "unknown field".
//!
//! # What counts
//!
//! A shape is the list of fields a type declares and the subset a literal
//! must set:
//!
//! - **Rust**: a `struct` with named fields; every field is required. Tuple
//!   and unit structs are skipped. A literal is `Name { .. }`,
//!   `path::Name { .. }`, `Name::<T> { .. }` or `Self { .. }` inside an
//!   `impl Name`. An `enum` variant with named fields is a shape of its own,
//!   and `E::V { .. }` a literal of it (see "Enum variants" below).
//! - **Go**: a `type Name struct { .. }`. A keyed literal (`T{A: 1}`) may
//!   omit fields, so it only breaks when it names a field that is gone; an
//!   unkeyed literal (`T{1, 2}`) must list every field, so it breaks when the
//!   field count changes. In a slice, array or map literal, the elements, map
//!   values and map keys written without their type (`[]T{{1, 2}}`,
//!   `map[string]*T{"a": {1, 2}}`) count too, and so do those of a named
//!   container type (`type Ts []T`, then `Ts{{1, 2}}`; or `type Tss [][]T`, then
//!   `Tss{{{1, 2}}}`; see "Named container types" below).
//! - **TypeScript**: an `interface` (without `extends`), a
//!   `type Name = { .. }`, or a named `class` / `abstract class` without
//!   `extends`; a property without `?` is required. Class shapes contain
//!   public instance data fields, including initialized and definite-assignment
//!   fields (an object literal receives no initializer defaults); static
//!   members and ordinary constructors are ignored. Private/protected/`#`
//!   fields, constructor parameter properties, instance methods, index
//!   signatures and other unreadable instance members make a class shape
//!   unknown. Index, call and construct signatures make an interface or object
//!   type unknown. A type with no fields (`interface Name {}`) accepts any
//!   object literal, so removing the last field breaks none. A literal is an
//!   object checked against the type:
//!   `const x: Name = { .. }`,
//!   `{ .. } satisfies Name`, `return { .. }` (or an arrow's `({ .. })`
//!   body) in a function declared to return `Name` (or `Promise<Name>` when
//!   async), and `f({ .. })` where `f` is a function of the same file
//!   (a `function` or a `const f = (..) =>`) whose parameter at that
//!   position is declared `Name`, or a function another TypeScript file of
//!   the merge exports (`export function f`, `export const f = (..) =>`,
//!   `export { f as g }`) and this file imports by name from a relative
//!   module (`import { f } from './m'`, `'../m.js'`, `'./dir'` for its
//!   `index.ts`). Default, namespace and package imports, re-exports, and
//!   modules outside the merge are not followed. Where the type is `Name[]` or
//!   `Array<Name>`, each object of an array literal counts. A type assertion
//!   `as Name` does not check missing properties and is not counted; a
//!   function declared more than once (overloads) or a call after a spread
//!   argument is skipped.
//!
//! A literal with a rest or spread (`..base`, `...base`) or a computed key
//! is never stale. Go and TypeScript literals are matched to types by the
//! last segment of the type name only (`pkg.T` and `T` are the same name).
//! Rust types are keyed by module path, from the file's path under `src/`
//! (`src/a/b.rs` and `src/a/b/mod.rs` are `crate::a::b`) and any inline
//! `mod`; a `#[path = "x.rs"] mod b;` moves `x.rs` (and the files it
//! declares in turn) to the module `b` of the declaring file, and a
//! `#[path = "x"] mod a { mod b; }` makes `x/b.rs` the module `a::b`. A Rust
//! literal resolves to the one struct of its name when only one module
//! declares it (`claims::Claim` and `Claim` are then the same name); where
//! several do, it resolves through its own module, its `use` declarations
//! and its written path (`crate::`, `self::`, `super::`, a child module,
//! or a crate of the merge by name), and a literal that resolves to none
//! or to more than one of them is never judged. Resolution follows `use`
//! declarations of other modules too, in the same version: a `pub use`
//! re-export (`crate::P` where `lib.rs` has `pub use a::P`), a private
//! import a child module reaches, glob imports (`use a::*`,
//! `use super::*`), and a `use` of a module read through the rest of a
//! path (`pub use a as b;` makes `b::P` mean `a::P`), as is a module a
//! glob brings in (`use a::*;` makes `b::P` mean `a::b::P`, unless the
//! module has its own `b`). A module's own
//! struct comes first, then its explicit `use` of the name (which shadows
//! globs, even when it names a type from outside the merge), then what its
//! globs bring in; two globs that bring in different structs leave the
//! literal unresolved, as does a chain of imports longer than a fixed
//! bound.
//!
//! A finding needs all of these, like the arity check: the shape is known in
//! base, ours, theirs and the merged result, and every file of the merge
//! that declares the name agrees on it; exactly one side changed it and the
//! merged result kept that side's shape; every literal of the name in base
//! and in the unchanged side fits the old shape, and every literal in the
//! changing side fits the new one; and the merged file has more literals
//! that fit the old shape but not the new one than the changing side had.
//!
//! # Enum variants (Rust)
//!
//! A variant with named fields (`enum E { V { a: u8 } }`) follows the rules of
//! a struct, as a type `V` of a module `E`; the finding's symbol is `E::V`
//! (bead yonk-z9wn5.18). Its literals are `E::V { .. }`, `Self::V { .. }` in an
//! `impl E`, and `V { .. }` after a `use` that names `V`. The elements of a
//! `vec![..]` count too when they are such a literal with a path, though the
//! parser leaves macro arguments as plain tokens. Patterns are not literals.
//!
//! Resolution is stricter than for structs: always by module path, never by
//! name alone, and not from the crate root for a plain first segment (`use
//! tracing::E` in a nested module is the external crate). These stay
//! unresolved or unknown, so nothing is reported:
//!
//! - tuple and unit variants, a variant or enum under `#[cfg(..)]`, and an
//!   enum declared in a function;
//! - a literal whose first path segment has more than one meaning in its
//!   module (two `use`s in two functions, a local `type E = ..`), or in a
//!   block with a glob import;
//! - a bare `V { .. }` a glob brings in (`use E::*`);
//! - paths through a type alias, `E::<T>::V { .. }`, and literals in any macro
//!   but `vec!`, or deeper inside a `vec!` element.
//!
//! # Named container types (Go)
//!
//! After `type Ts []T`, `[]*T`, `[N]T`, `map[K]T` or `map[K]*T`, the elements
//! and map values that `Ts{{1, 2}}` writes without their type are literals of
//! `T` (bead yonk-1lp83.126). They follow the rules above, and the message
//! names `Ts`. Containers directly inside containers are followed at any depth
//! (`[][]T`, `map[K][]T`, `[]map[K]T`; bead yonk-1lp83.288): only the untyped
//! literals exactly that deep are literals of `T`. `Ts` is only followed to `T`
//! when all of these hold:
//!
//! - `Ts` and `T` are in one package: the same directory and the same `package`
//!   clause. The literal is in it too, or writes `pkg.Ts` (see below);
//! - `T` is declared exactly once in that package in every version, and `Ts`
//!   exactly once in the version of the literal's side and in the merged
//!   result, with the same element type at the same depth wherever else it is
//!   declared. A declaration in a function and a type parameter of the name
//!   count too;
//! - both are declared at the top level, and neither is generic or an alias;
//! - no build constraint applies to the files of `Ts`, `T` and the literal.
//!
//! In another package, the literal is `pkg.Ts{{1, 2}}` (bead yonk-1lp83.250),
//! and these must hold too:
//!
//! - the file imports `pkg`, under an alias or the name in the `package` clause,
//!   from a path that is a module's path and then the directory of `Ts`;
//! - that path could lead to no other package of the merge: neither its end nor
//!   the end of a longer directory (`vendor/t/a` for `t/a`) names one;
//! - `Ts` is exported, and so is each field the literal sets.
//!
//! `go.mod` is not read, so the module's path is taken on trust, as it is for
//! `pkg.T{..}`.
//!
//! These are still missed: map keys without their type (`type M map[T]K`); a
//! container of a named one (`type Tss []Ts`) or of pointers to containers
//! (`type Tss []*[]T`); an element type of another package (`type Ts []b.T`);
//! `type U Ts`; aliases and generic types; a `Ts` whose element type one side
//! changed; a `Ts` or `T` declared in a file that is not part of the merge; and
//! a `Ts` that is dot-imported, in the root directory of the repository, or
//! behind an ambiguous import path.
//!
//! # A lost embedded lock (Go)
//!
//! A Go struct also gets the methods of its embedded fields. When one side
//! removes an embedded `sync.Mutex` or `sync.RWMutex`, whose methods are
//! known, and the other side uses one of them on the struct (`t.Lock()`), the
//! merge does not compile. That is a [`FindingKind::BrokenReference`]
//! (`T.Lock`), bead yonk-z9wn5.17. It needs all of these:
//!
//! - the variable is a parameter or the receiver, declared `T`, `*T`, `pkg.T`
//!   or `*pkg.T`, and its function binds that name only once and has no type
//!   parameters;
//! - `pkg` is imported from a path that ends with the directory (two elements
//!   or more) of exactly one package of the merge;
//! - `T` is declared once in each version, as a struct that is not generic,
//!   embeds nothing but the lock, and has no field or method named like any
//!   lock method;
//! - the side that removed the lock has no such use of `T` left;
//! - the files of the struct and of the use parse, and no build constraint
//!   applies to them.
//!
//! Two things stay unseen: a file outside the merge, or one too large or
//! broken to analyze, may declare `T.Lock`, and the module of the use may pin
//! an older release of the struct's package.
//!
//! # Lost promoted names (Go)
//!
//! The same happens to the fields and methods of any embedded struct (bead
//! yonk-1lp83.397): one side turns the embedded `O` of `K` into a named field
//! (`P O`), or removes it, and the other side uses `k.N` or `k.Run()`, which
//! `K` only had from `O`. That is a [`FindingKind::BrokenReference`] (`K.N`),
//! one for each file, `K` and `O`. It needs all of these:
//!
//! - `k` is a parameter or the receiver, a local (`var k K`) or a package
//!   variable of the use's own package, declared `K`, `*K`, `pkg.K` or
//!   `*pkg.K`. Its function has no type parameters, and binds the name only
//!   once, or never for a package variable. A local is only followed after its
//!   declaration and in its block, and its type's name must not be bound in
//!   the function;
//! - `pkg` is imported from a module's path and then the directory of exactly
//!   one package of the merge, as for "Named container types", and `K` and the
//!   used name are exported;
//! - `K` and `O` are in one package, and each is declared once in every
//!   version, as a struct that is not generic;
//! - `O` has the field or the method itself, in the version of the use's side
//!   and in the merged result;
//! - `K` has no field or method of that name in any version, and no method of
//!   that name has a receiver that could be `K` under another name;
//! - whatever else `K` embeds is known to lack the name: a struct of the
//!   package that embeds nothing, `sync.Mutex` or `sync.RWMutex`;
//! - the side that changed `K` has no use of a name of `O` on `K` left;
//! - the files of `K`, `O` and the use parse, no build constraint applies to
//!   the files involved, and a declaration in a `_test.go` file only counts for
//!   a use in one.
//!
//! As for a lock, a file outside the merge (one that neither side changed), or
//! one too large or broken to analyze, may declare a method `K.N` unseen. The
//! use is then fine and the finding wrong.
//!
//! These are still missed: an `O` of another package (`b.O`) or that is not a
//! struct; names promoted through two embedded structs; values whose type is
//! not written (`k := a.K{}`), named results and parameters of closures;
//! operands other than a plain name (`x.k.N`, `a.Z.N`, `(*k).N`); method
//! expressions (`K.Run`); the name of the embedded field itself (`k.O`); uses
//! outside functions; packages in the root directory of the repository, from
//! another package; and a `K`, `O` or variable declared in a file that is not
//! part of the merge.
//!
//! # Cost
//!
//! Base, ours and theirs are walked once each, on the trees the checks
//! already hold. The merged trees are only walked when some shape changed
//! on exactly one side. Named container types, and the untyped elements of
//! their literals at every depth, are recorded in those walks and only
//! followed when such a shape is a Go one. The lock check walks base only when
//! a base file has `sync.` and a merged one `ock`, and the rest only when the
//! merge lost a lock. The check of promoted names compares the embedded types
//! recorded in the first walks, and only walks the Go files again when one side
//! alone lost one: the merged version first, and the rest when that has a use
//! on such a struct.

use super::{mentions, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS};
use crate::Language;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// Languages whose literals can reach each other's types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Family {
    Rust,
    Go,
    Ts,
}

fn family(lang: Language) -> Option<Family> {
    if lang == Language::TypeScript || lang == Language::Tsx {
        Some(Family::Ts)
    } else if lang == Language::Go {
        Some(Family::Go)
    } else if lang.name() == "rust" {
        Some(Family::Rust)
    } else {
        None
    }
}

/// The fields a type declares.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Shape<'a> {
    Known {
        /// Every field, in declaration order.
        fields: Vec<&'a str>,
        /// The fields a keyed literal must set.
        required: BTreeSet<&'a str>,
    },
    /// Not readable, or declared more than once with different fields.
    Unknown,
}

/// The keys of one struct or object literal.
#[derive(Debug, Default)]
struct Literal<'a> {
    name: &'a str,
    /// Rust: the inline `mod`s around the literal (`a::b`, or empty).
    scope: String,
    /// Rust: the path written before the name (`crate::a` in
    /// `crate::a::P { .. }`), empty for a plain name.
    path: Vec<&'a str>,
    /// The module of the type the literal resolved to, set once every file
    /// is read (always `Some("")` outside Rust); `None`: unresolved.
    module: Option<String>,
    keys: BTreeSet<&'a str>,
    /// `Some(n)` for an unkeyed (positional) Go literal of `n` values.
    positional: Option<usize>,
    /// Has a rest, spread or computed key: never judged.
    open: bool,
    /// Rust: where the literal starts in its file.
    at: usize,
    /// Rust: read from the tokens of a `vec!`; only an enum variant's literal
    /// counts there.
    in_macro: bool,
    /// Go: the named container type (`type Ts []T`) whose literal this is an
    /// element of, when the element leaves out its type.
    container: Option<&'a str>,
}

impl<'a> Literal<'a> {
    /// Rust: the first segment as written, which a `use` may bind.
    fn first(&self) -> &'a str {
        self.path.first().copied().unwrap_or(self.name)
    }

    /// Rust: the literal's path and name, with `bind`, the `use` of its first
    /// segment, put in.
    fn expand(&self, bind: Option<&Use<'a>>) -> Option<(Vec<&'a str>, &'a str)> {
        Some(match bind {
            Some(u) if self.path.is_empty() => {
                let (name, segs) = u.path.split_last()?;
                (segs.to_vec(), *name)
            }
            Some(u) => {
                let mut segs = u.path.clone();
                segs.extend(self.path.iter().skip(1));
                (segs, self.name)
            }
            None => (self.path.clone(), self.name),
        })
    }

    /// Whether the literal resolved to type `name` of `module`.
    fn is(&self, module: &str, name: &str) -> bool {
        self.name == name && self.module.as_deref() == Some(module)
    }

    /// Whether the literal compiles against `shape`, a type of family `fam`.
    fn fits(&self, fam: Family, shape: &Shape) -> bool {
        let Shape::Known { fields, required } = shape else {
            return false;
        };
        if fam == Family::Ts && fields.is_empty() {
            return true; // `{}` has no excess property check.
        }
        if self.open {
            return true;
        }
        if let Some(n) = self.positional {
            return n == fields.len();
        }
        required.iter().all(|r| self.keys.contains(r))
            && self.keys.iter().all(|k| fields.contains(k))
    }
}

/// What one version of one file declares and writes.
#[derive(Debug, Default)]
struct Collected<'a> {
    /// Shapes by (inline `mod` scope, name); the scope is empty outside Rust.
    shapes: HashMap<(String, &'a str), Shape<'a>>,
    /// Rust: shapes of enum variants by (inline `mod` scope and the enum's
    /// name, variant): the enum acts as a module.
    variants: HashMap<(String, &'a str), Shape<'a>>,
    /// Rust: every type and trait declared, as (inline scope, name).
    types: Vec<(String, &'a str)>,
    /// Rust: the names `use` declarations bring in.
    uses: Vec<Use<'a>>,
    /// Rust: glob imports (`use a::*`).
    globs: Vec<Glob<'a>>,
    /// Rust: file modules declared (`mod name;`), with their `#[path]`.
    mods: Vec<ModDecl<'a>>,
    /// Rust: every module declared (`mod name;` or `mod name { .. }`), as
    /// (inline scope, name).
    children: Vec<(String, &'a str)>,
    literals: Vec<Literal<'a>>,
    /// TypeScript: each function's declared parameter types, by position;
    /// `None` for a function declared more than once differently.
    params: HashMap<&'a str, Option<Vec<Option<Ty<'a>>>>>,
    /// TypeScript: literals passed to a function by name, typed once the
    /// whole file is read (the function may be declared below the call).
    args: Vec<Arg<'a>>,
    /// TypeScript: what each name a top-level `import` binds comes from,
    /// `(module specifier, exported name)` for a named import of a relative
    /// module; `None` for any other import, or a name bound twice
    /// differently.
    imports: HashMap<&'a str, Option<(&'a str, &'a str)>>,
    /// TypeScript: the local name each exported name stands for
    /// (`export function f`, `export { f as g }`); `None` for a name
    /// exported twice differently. Re-exports and default exports are left
    /// out.
    exports: HashMap<&'a str, Option<&'a str>>,
    /// TypeScript: literals passed to an imported function, typed once
    /// every file of the merge is read (see [`ts_link_imports`]).
    pending: Vec<Arg<'a>>,
    /// Go: the name in the `package` clause.
    package: Option<&'a str>,
    /// Go: every declaration of a type name, at any depth.
    go_types: Vec<(&'a str, GoDecl<'a>)>,
    /// Go: what the file imports.
    go_imports: Vec<GoImport<'a>>,
    /// Go: the elements without a type in the literals of a named type (see
    /// [`go_follow_containers`]).
    elided: Vec<GoElided<'a>>,
    /// Go: each struct with a type of its package that it embeds (`O` or
    /// `*O`), at any depth.
    embeds: Vec<(&'a str, &'a str)>,
}

/// Go: an element without a type, in a literal of a type `Ts` or `pkg.Ts`.
#[derive(Debug)]
struct GoElided<'a> {
    /// The name before the dot, if any.
    qualifier: Option<&'a str>,
    /// The type's own name.
    name: &'a str,
    /// The type as written.
    written: &'a str,
    /// How many literals it is inside, up to and with the one of the type: 1
    /// for `{1}` in `Ts{{1}}`, 2 in `Ts{{{1}}}`.
    depth: usize,
    literal: Literal<'a>,
}

/// One Rust name a `use` declaration binds: `alias` in inline scope
/// `scope` stands for `path` (`use crate::a::P as Q;` -> `Q`, `[crate, a, P]`).
#[derive(Debug)]
struct Use<'a> {
    scope: String,
    /// The block (of a function) the `use` is in; `None` directly in a module.
    block: Option<Range<usize>>,
    alias: &'a str,
    path: Vec<&'a str>,
}

/// One Rust glob import, `use path::*`, in inline scope `scope`.
#[derive(Debug)]
struct Glob<'a> {
    scope: String,
    /// As in [`Use`].
    block: Option<Range<usize>>,
    path: Vec<&'a str>,
}

/// Whether a `use` in `block` of scope `scope` applies to literal `l`.
fn sees(l: &Literal, scope: &str, block: &Option<Range<usize>>) -> bool {
    l.scope == scope && block.as_ref().map_or(true, |b| b.contains(&l.at))
}

/// A Rust file module declaration, `#[path = "path"] mod name;` in inline
/// scope `scope` (outermost first) of its file. `dirs[i]` is the
/// `#[path = "dir"]` of inline module `scope[i]`, if it has one.
#[derive(Debug)]
struct ModDecl<'a> {
    scope: Vec<&'a str>,
    dirs: Vec<Option<&'a str>>,
    name: &'a str,
    path: Option<&'a str>,
}

/// A TypeScript type a literal is checked against: `Name`, or an array of
/// `Name` (`Name[]`, `Array<Name>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ty<'a> {
    One(&'a str),
    Many(&'a str),
}

/// An object literal passed as argument `index` of a call to `callee`:
/// directly, or (`in_array`) as an element of an array literal argument.
/// Its `name` is filled in from the callee's parameter type.
#[derive(Debug)]
struct Arg<'a> {
    callee: &'a str,
    index: usize,
    in_array: bool,
    literal: Literal<'a>,
}

/// Record `value` for `key`; a second, different value makes it `None`.
fn bind<K: std::hash::Hash + Eq, V: PartialEq>(map: &mut HashMap<K, Option<V>>, key: K, value: V) {
    map.entry(key)
        .and_modify(|v| {
            if v.as_ref() != Some(&value) {
                *v = None;
            }
        })
        .or_insert(Some(value));
}

/// Record `shape` for `name`; a second, different shape makes it unknown.
fn declare<'a, K: std::hash::Hash + Eq>(map: &mut HashMap<K, Shape<'a>>, key: K, shape: Shape<'a>) {
    map.entry(key)
        .and_modify(|s| {
            if *s != shape {
                *s = Shape::Unknown;
            }
        })
        .or_insert(shape);
}

/// (family, module, name); the module is empty outside Rust.
type Key<'a> = (Family, String, &'a str);

/// Report struct literals the merge kept that are written for fields one
/// side changed.
pub(super) fn missing_fields(files: &[FileAnalysis], out: &mut Vec<Finding>) {
    let _ = go_lost_embeds(files, out); // `None`: nothing to report.
                                        // (file, family, collected base / ours / theirs)
    let mut scanned = Vec::new();
    for f in files {
        let Some(fam) = family(f.lang) else { continue };
        let mut row: [Collected; 3] = Default::default();
        for (v, slot) in [BASE, OURS, THEIRS].into_iter().zip(row.iter_mut()) {
            let Some(c) = f.tree(v).and_then(|t| collect(fam, &t, f.src[v])) else {
                return; // A version can't be read: report nothing.
            };
            *slot = c;
        }
        scanned.push((f, fam, row));
    }
    if scanned.is_empty() {
        return;
    }
    let _ = go_lost_promotions(&scanned, out); // `None`: nothing to report.
                                               // TypeScript files by path, to type the literals passed to functions
                                               // imported from another file of the merge.
    let ts_paths: Vec<Option<&str>> = scanned
        .iter()
        .map(|(f, fam, _)| if *fam == Family::Ts { f.path } else { None })
        .collect();
    for v in 0..3 {
        ts_link_imports(&ts_paths, scanned.iter_mut().map(|s| &mut s.2[v]).collect());
    }

    // Rust: each file's crate and module, and every module that declares a
    // struct of a name in any version.
    let mut mods: Vec<RustFile> = scanned
        .iter()
        .map(|(f, fam, _)| match fam {
            Family::Rust => rust_file(f.path),
            _ => RustFile::default(),
        })
        .collect();
    let decls: Vec<_> = scanned
        .iter()
        .map(|(f, fam, row)| match fam {
            Family::Rust => (f.path, row.iter().flat_map(|c| &c.mods).collect()),
            _ => (None, Vec::new()),
        })
        .collect();
    follow_mod_paths(&decls, &mut mods);
    let mut declared: HashMap<&str, BTreeSet<String>> = HashMap::new();
    // Every module the merge shows to exist, in any version: each file's
    // module and its parents, and each `mod` item.
    // Types count as modules: one shadows what a glob brings in.
    let mut modules: HashSet<String> = HashSet::new();
    let mut variants: HashMap<&str, BTreeSet<String>> = HashMap::new();
    for ((_, fam, row), m) in scanned.iter().zip(&mods) {
        if *fam != Family::Rust {
            continue;
        }
        for i in 0..=m.module.len() {
            modules.insert(module_key(&m.krate, &m.module[..i]));
        }
        for c in row {
            for (scope, name) in c.shapes.keys() {
                declared.entry(name).or_default().insert(m.module(scope));
            }
            for (scope, name) in c.variants.keys() {
                variants.entry(name).or_default().insert(m.module(scope));
            }
            for (scope, name) in c.children.iter().chain(&c.types) {
                let mut segs = m.module.clone();
                segs.extend(scope.split("::").filter(|s| !s.is_empty()));
                segs.push(name);
                modules.insert(module_key(&m.krate, &segs));
            }
        }
    }
    let crates: Vec<(&str, &str)> = mods
        .iter()
        .filter_map(|m| Some((m.name.as_deref()?, m.krate.as_str())))
        .collect();
    let resolver = |declared, strict| Resolver {
        declared,
        modules: &modules,
        crates: &crates,
        strict,
    };
    let resolvers = Resolvers {
        structs: resolver(&declared, false),
        variants: resolver(&variants, true),
        enums: variants
            .values()
            .flatten()
            .map(|module| last_segment(module))
            .collect(),
    };
    for v in 0..3 {
        let imports = imports(
            scanned
                .iter()
                .zip(&mods)
                .filter_map(|(s, m)| (s.1 == Family::Rust).then_some((m, &s.2[v]))),
        );
        for ((_, fam, row), m) in scanned.iter_mut().zip(&mods) {
            resolvers.resolve(*fam, m, &mut row[v], &imports);
        }
    }

    // Shapes across all files of a family, per version.
    let mut shapes: [HashMap<Key, Shape>; 3] = Default::default();
    for ((_, fam, row), m) in scanned.iter().zip(&mods) {
        for (v, c) in row.iter().enumerate() {
            for ((scope, name), shape) in c.shapes.iter().chain(&c.variants) {
                let key = (*fam, module_of(*fam, m, scope), *name);
                declare(&mut shapes[v], key, shape.clone());
            }
        }
    }
    // Names whose shape changed on exactly one side:
    // (family, name) -> (changing side, old, new).
    let mut changed: BTreeMap<Key, (MergeSide, Shape, Shape)> = BTreeMap::new();
    for (key, base) in &shapes[0] {
        let (Some(ours), Some(theirs)) = (shapes[1].get(key), shapes[2].get(key)) else {
            continue;
        };
        if [base, ours, theirs].contains(&&Shape::Unknown) {
            continue;
        }
        let entry = match (ours != base, theirs != base) {
            (true, false) => (MergeSide::Ours, base.clone(), ours.clone()),
            (false, true) => (MergeSide::Theirs, base.clone(), theirs.clone()),
            _ => continue,
        };
        changed.insert(key.clone(), entry);
    }
    if changed.is_empty() {
        return;
    }

    // The merged result must have kept the changing side's shape.
    let mut merged = Vec::with_capacity(scanned.len());
    for (f, fam, _) in &scanned {
        let Some(c) = f
            .tree(MERGED)
            .and_then(|t| collect(*fam, &t, f.src[MERGED]))
        else {
            return;
        };
        merged.push(c);
    }
    ts_link_imports(&ts_paths, merged.iter_mut().collect());
    let imports = imports(
        scanned
            .iter()
            .zip(&mods)
            .zip(&merged)
            .filter_map(|((s, m), c)| (s.1 == Family::Rust).then_some((m, c))),
    );
    for (((_, fam, _), m), c) in scanned.iter().zip(&mods).zip(merged.iter_mut()) {
        resolvers.resolve(*fam, m, c, &imports);
    }
    let mut merged_shapes: HashMap<Key, Shape> = HashMap::new();
    for (((_, fam, _), c), m) in scanned.iter().zip(&merged).zip(&mods) {
        for ((scope, name), shape) in c.shapes.iter().chain(&c.variants) {
            let key = (*fam, module_of(*fam, m, scope), *name);
            declare(&mut merged_shapes, key, shape.clone());
        }
    }
    changed.retain(|key, (_, _, new)| merged_shapes.get(key) == Some(&*new));
    go_follow_containers(&mut scanned, &mut merged, &changed);

    // Every existing literal must fit the shape its author saw; otherwise
    // the name also means something else and the check stays quiet.
    let row_index = |side: MergeSide| match side {
        MergeSide::Ours => 1,
        MergeSide::Theirs => 2,
    };
    changed.retain(|(fam, module, name), (side, old, new)| {
        let x = row_index(*side);
        let y = row_index(side.other());
        scanned.iter().filter(|s| s.1 == *fam).all(|(_, _, row)| {
            let fits = |c: &Collected, shape: &Shape| {
                c.literals
                    .iter()
                    .filter(|l| l.is(module, name))
                    .all(|l| l.fits(*fam, shape))
            };
            fits(&row[0], old) && fits(&row[y], old) && fits(&row[x], new)
        })
    });

    for ((f, fam, row), m) in scanned.iter().zip(&merged) {
        for ((cfam, module, name), (side, old, new)) in &changed {
            let name = *name;
            if cfam != fam {
                continue;
            }
            let is_stale =
                |l: &&Literal| l.is(module, name) && l.fits(*cfam, old) && !l.fits(*cfam, new);
            let stale = |c: &Collected| c.literals.iter().filter(is_stale).count();
            let kept = stale(m);
            let own = stale(&row[row_index(*side)]);
            if kept <= own {
                continue;
            }
            let extra = kept - own;
            // Go: the named container types, if every stale literal is in one.
            let containers: Option<BTreeSet<&str>> = m
                .literals
                .iter()
                .filter(is_stale)
                .map(|l| l.container)
                .collect();
            // No struct shares a module path with a variant: `E` would be
            // both an enum and a module.
            let is_variant = variants.get(name).is_some_and(|m| m.contains(module));
            let name = match is_variant {
                true => format!("{}::{name}", last_segment(module)),
                false => name.to_string(),
            };
            let mut message = message(&name, *side, old, new, extra);
            if let Some(containers) = containers {
                let list: Vec<String> = containers.iter().map(|c| format!("`{c}`")).collect();
                message.push_str(&format!(" (in a literal of {})", list.join(", ")));
            }
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::MissingField,
                message,
                symbol: name,
                side: Some(*side),
            });
        }
    }
}

fn message(name: &str, side: MergeSide, old: &Shape, new: &Shape, extra: usize) -> String {
    let (Shape::Known { fields: of, .. }, Shape::Known { fields: nf, .. }) = (old, new) else {
        return String::new(); // Unreachable: only known shapes change.
    };
    let list = |xs: Vec<&&str>| {
        xs.iter()
            .map(|x| format!("`{x}`"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let added: Vec<&&str> = nf.iter().filter(|f| !of.contains(f)).collect();
    let removed: Vec<&&str> = of.iter().filter(|f| !nf.contains(f)).collect();
    let mut change = Vec::new();
    if !added.is_empty() {
        change.push(format!(
            "added field{} {}",
            if added.len() == 1 { "" } else { "s" },
            list(added)
        ));
    }
    if !removed.is_empty() {
        change.push(format!(
            "removed field{} {}",
            if removed.len() == 1 { "" } else { "s" },
            list(removed)
        ));
    }
    if change.is_empty() {
        change.push("changed the fields".to_string());
    }
    format!(
        "{} {} {} `{name}`, but {} added {extra} `{name}` literal{} written for the old fields \
         that the merge kept",
        side.name(),
        change.join(" and "),
        if added_only(of, nf) { "to" } else { "of" },
        side.other().name(),
        if extra == 1 { "" } else { "s" },
    )
}

fn added_only(old: &[&str], new: &[&str]) -> bool {
    old.iter().all(|f| new.contains(f)) && new.len() > old.len()
}

/// Walk `tree` (parsed from `src`) for type shapes and literals. `None` if
/// the tree has a syntax error: its literals can't be trusted.
fn collect<'a>(fam: Family, tree: &Tree, src: &'a str) -> Option<Collected<'a>> {
    let root = tree.root_node();
    if root.has_error() {
        return None;
    }
    let mut out = Collected::default();
    // Iterative walk: deep trees must not overflow the stack.
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        match fam {
            Family::Rust => rust_node(node, src, &mut out),
            Family::Go => go_node(node, src, &mut out),
            Family::Ts => ts_node(node, src, &mut out),
        }
        if cursor.goto_first_child() || cursor.goto_next_sibling() {
            continue;
        }
        loop {
            if !cursor.goto_parent() {
                ts_resolve_args(&mut out);
                return Some(out);
            }
            if cursor.goto_next_sibling() {
                break;
            }
        }
    }
}

fn text<'a>(n: Node, src: &'a str) -> Option<&'a str> {
    src.get(n.byte_range())
}

fn known<'a>(fields: Vec<&'a str>, required: BTreeSet<&'a str>) -> Shape<'a> {
    Shape::Known { fields, required }
}

// ----------------------------------------------------------------- Rust

fn rust_node<'a>(node: Node, src: &'a str, out: &mut Collected<'a>) {
    match node.kind() {
        "struct_item" => {
            let Some(name) = node.child_by_field_name("name").and_then(|n| text(n, src)) else {
                return;
            };
            let key = (rust_scope(node, src), name);
            let shape = match node.child_by_field_name("body") {
                Some(body) if body.kind() == "field_declaration_list" => rust_fields(body, src),
                _ => Shape::Unknown, // Tuple or unit struct.
            };
            out.types.push(key.clone());
            declare(&mut out.shapes, key, shape);
        }
        "enum_item" => rust_enum(node, src, out),
        "union_item" | "trait_item" | "type_item" => {
            // `type Error = E;` in an `impl` is reached through `Self::` only.
            let in_impl = node
                .parent()
                .and_then(|p| p.parent())
                .is_some_and(|p| p.kind() == "impl_item");
            if let Some(name) = node.child_by_field_name("name").and_then(|n| text(n, src)) {
                if !in_impl {
                    out.types.push((rust_scope(node, src), name));
                }
            }
        }
        "macro_invocation" => {
            let name = node.child_by_field_name("macro");
            if name.and_then(|n| text(n, src)) == Some("vec") {
                rust_vec(node, src, out);
            }
        }
        "struct_expression" => {
            let (Some(ty), Some(body)) = (
                node.child_by_field_name("name"),
                node.child_by_field_name("body"),
            ) else {
                return;
            };
            let Some((path, name)) = rust_type_name(node, ty, src) else {
                return;
            };
            let mut keys = BTreeSet::new();
            let mut open = false;
            let mut c = body.walk();
            for f in body.named_children(&mut c) {
                match f.kind() {
                    "field_initializer" => {
                        match f.child_by_field_name("field").and_then(|n| text(n, src)) {
                            Some(k) => {
                                keys.insert(k);
                            }
                            None => open = true,
                        }
                    }
                    "shorthand_field_initializer" => {
                        let mut c = f.walk();
                        let id = f.named_children(&mut c).find(|n| n.kind() == "identifier");
                        match id.and_then(|n| text(n, src)) {
                            Some(k) => {
                                keys.insert(k);
                            }
                            None => open = true,
                        }
                    }
                    "base_field_initializer" => open = true,
                    _ => {}
                }
                // A conditional field initializer: can't judge.
                let mut c = f.walk();
                if f.named_children(&mut c)
                    .any(|n| n.kind() == "attribute_item")
                {
                    open = true;
                }
            }
            out.literals.push(Literal {
                name,
                scope: rust_scope(node, src),
                path,
                keys,
                positional: None,
                open,
                module: None,
                at: node.start_byte(),
                in_macro: false,
                container: None,
            });
        }
        "mod_item" => {
            let Some(name) = node.child_by_field_name("name").and_then(|n| text(n, src)) else {
                return;
            };
            out.children.push((rust_scope(node, src), name));
            if node.child_by_field_name("body").is_none() {
                let (scope, dirs) = rust_inline_mods(node, src).into_iter().unzip();
                out.mods.push(ModDecl {
                    scope,
                    dirs,
                    name,
                    path: rust_path_attr(node, src),
                });
            }
        }
        "use_declaration" => {
            if let Some(arg) = node.child_by_field_name("argument") {
                let place = (rust_scope(node, src), rust_block(node));
                rust_use(arg, src, &[], &place, out);
            }
        }
        _ => {}
    }
}

/// The fields a struct or an enum variant declares in `body`, all required.
fn rust_fields<'a>(body: Node, src: &'a str) -> Shape<'a> {
    let mut fields = Vec::new();
    let mut c = body.walk();
    for f in body.named_children(&mut c) {
        match f.kind() {
            "field_declaration" => match f.child_by_field_name("name").and_then(|n| text(n, src)) {
                Some(n) => fields.push(n),
                None => return Shape::Unknown,
            },
            // Attributes (`#[cfg(..)]` makes a field conditional: unknown)
            // and comments.
            "attribute_item" if text(f, src).is_some_and(|t| t.starts_with("#[cfg")) => {
                return Shape::Unknown;
            }
            _ => {}
        }
    }
    let required = fields.iter().copied().collect();
    known(fields, required)
}

/// Record the variants of an `enum_item`.
fn rust_enum<'a>(node: Node, src: &'a str, out: &mut Collected<'a>) {
    let (Some(name), Some(body)) = (
        node.child_by_field_name("name").and_then(|n| text(n, src)),
        node.child_by_field_name("body"),
    ) else {
        return;
    };
    let mut segs = rust_scope_segs(node, src);
    out.types.push((segs.join("::"), name));
    segs.push(name);
    let scope = segs.join("::");
    // Another enum may take its place where the `cfg` is off, and no path
    // leads to an enum in a function.
    let mut unclear = !matches!(super::paths_rust::scope(node, src), Some((_, false)));
    let mut p = node.prev_named_sibling();
    while let Some(n) = p.filter(|n| n.kind() == "attribute_item" || n.is_extra()) {
        unclear |= text(n, src).is_some_and(|t| t.starts_with("#[cfg("));
        p = n.prev_named_sibling();
    }
    let mut cfg = false;
    let mut c = body.walk();
    for v in body.named_children(&mut c) {
        match v.kind() {
            "attribute_item" => cfg |= text(v, src).is_some_and(|t| t.starts_with("#[cfg")),
            "enum_variant" => {
                let shape = match v.child_by_field_name("body") {
                    Some(b) if b.kind() == "field_declaration_list" && !cfg && !unclear => {
                        rust_fields(b, src)
                    }
                    _ => Shape::Unknown,
                };
                cfg = false;
                if let Some(v) = v.child_by_field_name("name").and_then(|n| text(n, src)) {
                    declare(&mut out.variants, (scope.clone(), v), shape);
                }
            }
            _ => {}
        }
    }
}

/// Record the elements of a `vec![..]` that are exactly a literal with a path
/// (`E::V { .. }`). The parser leaves them as tokens.
fn rust_vec<'a>(node: Node, src: &'a str, out: &mut Collected<'a>) {
    let mut c = node.walk();
    let Some(tree) = node
        .named_children(&mut c)
        .find(|n| n.kind() == "token_tree")
    else {
        return;
    };
    let tokens = token_tree(tree);
    // A closure's parameters are patterns.
    if tokens.iter().any(|t| matches!(t.kind(), "|" | "||")) {
        return;
    }
    for element in tokens.split(|t| matches!(t.kind(), "," | ";")) {
        if let Some(l) = rust_vec_element(node, element, src) {
            out.literals.push(l);
        }
    }
}

/// The tokens between the delimiters of a `token_tree`, without comments.
fn token_tree(tree: Node) -> Vec<Node> {
    let mut tokens = super::paths_rust::children(tree);
    tokens.pop();
    if !tokens.is_empty() {
        tokens.remove(0);
    }
    tokens
}

/// Whether token `t` is a name, raw (`r#type`) or a word the parser has a
/// token of its own for (`default`, `str`).
fn is_rust_name(t: &str) -> bool {
    is_ident(t.strip_prefix("r#").unwrap_or(t))
}

/// `element`, one element of the `vec!` at `node`, if it is a literal with a
/// path.
fn rust_vec_element<'a>(node: Node, element: &[Node], src: &'a str) -> Option<Literal<'a>> {
    let (body, written) = element.split_last()?;
    if body.kind() != "token_tree" || !text(*body, src)?.starts_with('{') {
        return None;
    }
    let mut path = Vec::new();
    for (i, t) in written.iter().enumerate() {
        let t = text(*t, src)?;
        match i % 2 {
            0 if is_rust_name(t) => path.push(t),
            1 if t == "::" => {}
            _ => return None,
        }
    }
    if written.len() % 2 == 0 {
        return None; // Empty, or ends with `::`.
    }
    let name = path.pop()?;
    if path.is_empty() {
        return None;
    }
    let path = rust_self_path(node, path, src)?;
    let mut keys = BTreeSet::new();
    let mut open = false;
    let tokens = token_tree(*body);
    let mut parts = tokens.split(|t| t.kind() == ",").peekable();
    while let Some(part) = parts.next() {
        let key = match part {
            [] if parts.peek().is_none() => continue, // After the last `,`.
            [k] => text(*k, src),
            [k, colon, _, ..] if colon.kind() == ":" => text(*k, src),
            _ => None,
        };
        match key.filter(|k| is_rust_name(k)) {
            Some(k) => {
                keys.insert(k);
            }
            None => open = true, // `..base`, `#[cfg(..)]`, or a `<A, B>`.
        }
    }
    Some(Literal {
        name,
        scope: rust_scope(node, src),
        path,
        keys,
        open,
        at: node.start_byte(),
        in_macro: true,
        ..Literal::default()
    })
}

/// The written path of a literal at `node`, with a lone `Self` (`Self::V {
/// .. }`) replaced by the path and name of the type of the `impl` around it.
fn rust_self_path<'a>(node: Node, path: Vec<&'a str>, src: &'a str) -> Option<Vec<&'a str>> {
    if path != ["Self"] {
        return Some(path);
    }
    let mut p = node.parent();
    while let Some(n) = p {
        match n.kind() {
            "impl_item" => {
                let mut t = n.child_by_field_name("type")?;
                if t.kind() == "generic_type" {
                    t = t.child_by_field_name("type")?;
                }
                return match t.kind() {
                    "type_identifier" | "scoped_type_identifier" | "scoped_identifier" => {
                        Some(rust_path(text(t, src)?))
                    }
                    _ => None,
                };
            }
            "trait_item" => return None,
            _ => p = n.parent(),
        }
    }
    None
}

/// The block a `use` declaration is in; `None` directly in a module.
fn rust_block(node: Node) -> Option<Range<usize>> {
    let p = node.parent()?;
    (!matches!(p.kind(), "source_file" | "declaration_list")).then(|| p.byte_range())
}

/// The type of a struct literal as (written path, name): `a::B` ->
/// (`[a]`, `B`), `B::<T>` -> (`[]`, `B`), `Self` -> the type of the
/// enclosing `impl`, `Self::V` -> (that type, `V`).
fn rust_type_name<'a>(literal: Node, ty: Node, src: &'a str) -> Option<(Vec<&'a str>, &'a str)> {
    let scoped = |t: Node| -> Option<(Option<&'a str>, &'a str)> {
        Some((
            t.child_by_field_name("path").and_then(|p| text(p, src)),
            text(t.child_by_field_name("name")?, src)?,
        ))
    };
    let (path, name) = match ty.kind() {
        "type_identifier" => (None, text(ty, src)?),
        "scoped_type_identifier" => scoped(ty)?,
        "generic_type_with_turbofish" => {
            let t = ty.child_by_field_name("type")?;
            match t.kind() {
                "type_identifier" => (None, text(t, src)?),
                "scoped_identifier" => scoped(t)?,
                _ => return None,
            }
        }
        _ => return None,
    };
    let path = match path {
        Some(p) => rust_path(p),
        None => Vec::new(),
    };
    if name != "Self" {
        return Some((rust_self_path(literal, path, src)?, name));
    }
    let mut p = literal.parent();
    while let Some(n) = p {
        if n.kind() == "impl_item" {
            let t = n.child_by_field_name("type")?;
            let name = match t.kind() {
                "type_identifier" => text(t, src),
                "generic_type" => text(t.child_by_field_name("type")?, src),
                _ => None,
            };
            return Some((Vec::new(), name?));
        }
        p = n.parent();
    }
    None
}

/// The segments of a written Rust path (`crate :: a::B` -> `[crate, a, B]`).
/// A segment that is no plain name (`<T as X>`, or empty for a leading
/// `::`) never names a module of the merge.
fn rust_path(t: &str) -> Vec<&str> {
    t.split("::").map(str::trim).collect()
}

/// The inline `mod`s around `node`, outermost first (`a::b`, or empty).
fn rust_scope(node: Node, src: &str) -> String {
    rust_scope_segs(node, src).join("::")
}

/// The inline `mod`s around `node`, outermost first.
fn rust_scope_segs<'a>(node: Node, src: &'a str) -> Vec<&'a str> {
    rust_inline_mods(node, src)
        .into_iter()
        .map(|(name, _)| name)
        .collect()
}

/// The inline `mod`s around `node`, outermost first, each with its
/// `#[path = "dir"]` attribute, if it has one.
fn rust_inline_mods<'a>(node: Node, src: &'a str) -> Vec<(&'a str, Option<&'a str>)> {
    let mut mods = Vec::new();
    let mut p = node.parent();
    while let Some(n) = p {
        if n.kind() == "mod_item" {
            if let Some(name) = n.child_by_field_name("name").and_then(|x| text(x, src)) {
                mods.push((name, rust_path_attr(n, src)));
            }
        }
        p = n.parent();
    }
    mods.reverse();
    mods
}

/// The path of a `#[path = "file.rs"]` attribute on item `node`, if it has
/// a plain one (no escapes, not a raw string).
fn rust_path_attr<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    let mut p = node.prev_named_sibling();
    while let Some(n) = p {
        match n.kind() {
            "attribute_item" => {
                let mut c = n.walk();
                let attr = n.named_children(&mut c).find(|a| a.kind() == "attribute");
                if let Some(attr) = attr {
                    let mut c = attr.walk();
                    let is_path = attr
                        .named_children(&mut c)
                        .next()
                        .and_then(|i| text(i, src))
                        .is_some_and(|t| t == "path");
                    if is_path {
                        let v = text(attr.child_by_field_name("value")?, src)?;
                        let v = v.strip_prefix('"')?.strip_suffix('"')?;
                        return (!v.contains('\\') && !v.is_empty()).then_some(v);
                    }
                }
            }
            "line_comment" | "block_comment" => {}
            _ => return None,
        }
        p = n.prev_named_sibling();
    }
    None
}

/// Record the names one `use` tree binds, and its globs; `place` is the
/// inline scope and the block it is in.
fn rust_use<'a>(
    node: Node,
    src: &'a str,
    prefix: &[&'a str],
    place: &(String, Option<Range<usize>>),
    out: &mut Collected<'a>,
) {
    let (scope, block) = place;
    let joined = |p: &'a str| {
        let mut path = prefix.to_vec();
        path.extend(rust_path(p));
        if path.last() == Some(&"self") {
            path.pop(); // `use a::{self}` binds `a`.
        }
        path
    };
    match node.kind() {
        "identifier" | "scoped_identifier" | "crate" | "self" | "super" => {
            let Some(path) = text(node, src).map(joined) else {
                return;
            };
            if let Some(&alias) = path.last() {
                out.uses.push(Use {
                    scope: scope.clone(),
                    block: block.clone(),
                    alias,
                    path,
                });
            }
        }
        "use_as_clause" => {
            let (Some(path), Some(alias)) = (
                node.child_by_field_name("path").and_then(|n| text(n, src)),
                node.child_by_field_name("alias").and_then(|n| text(n, src)),
            ) else {
                return;
            };
            if alias != "_" {
                out.uses.push(Use {
                    scope: scope.clone(),
                    block: block.clone(),
                    alias,
                    path: joined(path),
                });
            }
        }
        "scoped_use_list" => {
            let mut path = prefix.to_vec();
            if let Some(p) = node.child_by_field_name("path").and_then(|n| text(n, src)) {
                path.extend(rust_path(p));
            }
            if let Some(list) = node.child_by_field_name("list") {
                rust_use(list, src, &path, place, out);
            }
        }
        "use_list" => {
            let mut c = node.walk();
            for item in node.named_children(&mut c) {
                rust_use(item, src, prefix, place, out);
            }
        }
        "use_wildcard" => {
            let mut path = prefix.to_vec();
            let mut c = node.walk();
            if let Some(p) = node.named_children(&mut c).next() {
                match text(p, src) {
                    Some(t) if p.kind() != "metavariable" => path.extend(rust_path(t)),
                    _ => return,
                }
            }
            if !path.is_empty() {
                out.globs.push(Glob {
                    scope: scope.clone(),
                    block: block.clone(),
                    path,
                });
            }
        }
        _ => {} // Comments.
    }
}

/// Where a Rust file sits in its crate.
#[derive(Debug, Default)]
struct RustFile<'a> {
    /// The crate: the path up to `src`, or the file itself for a crate root
    /// outside `src/` (`tests/x.rs`, `build.rs`, `src/bin/x.rs`); empty for
    /// a merge without paths.
    krate: String,
    /// The crate's name as other crates write it (`crates/yonk-core/src` ->
    /// `yonk_core`), if the path shows one.
    name: Option<String>,
    /// The file's module path in its crate (`src/a/b.rs` -> `[a, b]`).
    module: Vec<&'a str>,
}

impl RustFile<'_> {
    /// The module key of inline scope `scope` of this file.
    fn module(&self, scope: &str) -> String {
        let mut segs = self.module.clone();
        segs.extend(scope.split("::").filter(|s| !s.is_empty()));
        module_key(&self.krate, &segs)
    }
}

fn module_key(krate: &str, segs: &[&str]) -> String {
    format!("{krate}#{}", segs.join("::"))
}

/// The last segment of a module key: an enum's name, for its variants.
fn last_segment(module: &str) -> &str {
    module.rsplit(['#', ':']).next().unwrap_or(module)
}

/// The module key of a type declared in inline scope `scope` of `file`:
/// empty outside Rust, where types are matched by name alone.
fn module_of(fam: Family, file: &RustFile, scope: &str) -> String {
    match fam {
        Family::Rust => file.module(scope),
        _ => String::new(),
    }
}

/// Where Rust file `path` sits (see [`RustFile`]).
fn rust_file(path: Option<&str>) -> RustFile<'_> {
    let Some(path) = path else {
        return RustFile::default();
    };
    let comps: Vec<&str> = path
        .split(['/', '\\'])
        .filter(|c| !c.is_empty() && *c != ".")
        .collect();
    let own_crate = || RustFile {
        krate: path.to_string(),
        ..RustFile::default()
    };
    let Some(i) = comps
        .iter()
        .rposition(|c| *c == "src")
        .filter(|&i| i + 1 < comps.len())
    else {
        return own_crate();
    };
    let mut module = comps[i + 1..].to_vec();
    if module.len() > 1 && module[0] == "bin" {
        return own_crate();
    }
    if let Some(last) = module.last_mut() {
        *last = last.strip_suffix(".rs").unwrap_or(last);
    }
    match module.as_slice() {
        [only] if *only == "lib" || *only == "main" => module.clear(),
        [.., last] if *last == "mod" => {
            module.pop();
        }
        _ => {}
    }
    RustFile {
        krate: comps[..=i].join("/"),
        name: i
            .checked_sub(1)
            .and_then(|p| comps.get(p))
            .map(|n| n.replace('-', "_")),
        module,
    }
}

/// The parts of a relative file path, with `.` and `..` resolved; `None`
/// if it is absolute or climbs out of the merge's root.
fn path_parts<'a>(parts: impl IntoIterator<Item = &'a str>) -> Option<Vec<&'a str>> {
    let mut out = Vec::new();
    for c in parts {
        match c {
            "" | "." => {}
            ".." => {
                out.pop()?;
            }
            c => out.push(c),
        }
    }
    Some(out)
}

/// The parts of a `#[path]` value; `None` for an absolute path.
fn rel_path(p: &str) -> Option<Vec<&str>> {
    let absolute = p.starts_with(['/', '\\']) || p.contains(':');
    (!absolute).then(|| p.split(['/', '\\']).collect())
}

impl ModDecl<'_> {
    /// Whether the declaration or an inline module around it has a
    /// `#[path]`.
    fn has_path(&self) -> bool {
        self.path.is_some() || self.dirs.iter().any(Option::is_some)
    }
}

/// How many rounds [`follow_mod_paths`] runs: each round follows one more
/// level of files moved by `#[path]`.
const MAX_PATH_ROUNDS: usize = 8;

/// Move Rust files that a `#[path = ".."] mod name;` loads to the module
/// that declares them: `#[path = "x.rs"] mod b;` in `src/lib.rs` makes
/// `src/x.rs` the module `crate::b`, not `crate::x`. `decls[i]` is file
/// `i`'s path and its file module declarations in base, ours and theirs.
/// A file loaded through `#[path]` is a "mod-rs" file: its own `mod c;`
/// is `c.rs` (or `c/mod.rs`) beside it, so plain `mod` declarations of a
/// moved file move their files too. A `#[path = "dir"]` on an inline
/// module (`#[path = "x"] mod a { mod b; }`) is the directory its file
/// modules sit in (`x/b.rs`, relative to the declaring file's directory).
/// A file that two declarations place in different modules keeps the
/// module its own path gives.
fn follow_mod_paths<'a>(decls: &[(Option<&'a str>, Vec<&ModDecl<'a>>)], mods: &mut [RustFile<'a>]) {
    if decls.iter().all(|(_, d)| d.iter().all(|d| !d.has_path())) {
        return; // No `#[path]`: every file is where its path says.
    }
    let files: Vec<Option<Vec<&str>>> = decls
        .iter()
        .map(|(p, _)| p.and_then(|p| path_parts(p.split(['/', '\\']))))
        .collect();
    let mut index: HashMap<&[&str], usize> = HashMap::new();
    for (i, f) in files.iter().enumerate() {
        if let Some(f) = f {
            index.insert(f, i);
        }
    }
    // Per file: (moved, loaded through `#[path]`).
    let mut state = vec![(false, false); mods.len()];
    for _ in 0..MAX_PATH_ROUNDS {
        // File -> (crate, crate name, module, through `#[path]`); `None`
        // where declarations disagree.
        type Place<'a> = Option<(String, Option<String>, Vec<&'a str>, bool)>;
        let mut placed: HashMap<usize, Place> = HashMap::new();
        for (i, ((_, ds), file)) in decls.iter().zip(&files).enumerate() {
            let Some((stem, dir)) = file.as_ref().and_then(|f| f.split_last()) else {
                continue;
            };
            let (moved, loaded) = state[i];
            let mod_rs = loaded || matches!(*stem, "lib.rs" | "main.rs" | "mod.rs");
            let stem = stem.strip_suffix(".rs").unwrap_or(stem);
            for d in ds {
                if !d.has_path() && !moved {
                    continue; // Where its own path puts it already.
                }
                // The directory the declaration's file sits in, as rustc
                // finds it: a non-mod-rs file's stem is a directory only
                // below an inline module or for a plain `mod`; an inline
                // module's `#[path]` is joined to the directory so far in
                // place of its name, and drops a pending stem.
                let mut base = dir.to_vec();
                let mut stem = (!mod_rs).then_some(stem);
                let mut lost = false;
                for (name, path) in d.scope.iter().zip(&d.dirs) {
                    match path {
                        Some(p) => match rel_path(p) {
                            Some(p) => {
                                base.extend(p);
                                stem = None;
                            }
                            None => lost = true,
                        },
                        None => {
                            base.extend(stem.take());
                            base.push(name);
                        }
                    }
                }
                if lost {
                    continue; // An absolute directory: not in the merge.
                }
                // The files the declaration may load, as indexes of `files`.
                let file = format!("{}.rs", d.name);
                let tails: Vec<Vec<&str>> = match d.path {
                    Some(p) => rel_path(p).into_iter().collect(),
                    None => {
                        base.extend(stem);
                        vec![vec![file.as_str()], vec![d.name, "mod.rs"]]
                    }
                };
                let targets: Vec<usize> = tails
                    .into_iter()
                    .filter_map(|tail| path_parts(base.iter().copied().chain(tail)))
                    .filter_map(|t| index.get(t.as_slice()).copied())
                    .collect();
                let mut module = mods[i].module.clone();
                module.extend(&d.scope);
                module.push(d.name);
                let place = (
                    mods[i].krate.clone(),
                    mods[i].name.clone(),
                    module,
                    d.path.is_some(),
                );
                for j in targets {
                    placed
                        .entry(j)
                        .and_modify(|p| {
                            if p.as_ref() != Some(&place) {
                                *p = None;
                            }
                        })
                        .or_insert_with(|| Some(place.clone()));
                }
            }
        }
        let mut changed = false;
        for (j, place) in placed {
            let Some((krate, name, module, loaded)) = place else {
                continue;
            };
            let m = &mut mods[j];
            if m.krate != krate || m.module != module || state[j] != (true, loaded) {
                *m = RustFile {
                    krate,
                    name,
                    module,
                };
                state[j] = (true, loaded);
                changed = true;
            }
        }
        if !changed {
            return;
        }
    }
}

/// The `use` declarations of one Rust module (of one version), which other
/// modules see through `pub use` re-exports and glob imports.
#[derive(Debug, Default)]
struct Imports<'a> {
    /// (alias, path, in a block) of each name a `use` binds.
    named: Vec<(&'a str, Vec<&'a str>, bool)>,
    /// (module path, in a block) of each glob import.
    globs: Vec<(Vec<&'a str>, bool)>,
}

/// The imports of every Rust module of one version.
#[derive(Debug, Default)]
struct Imported<'a> {
    /// By module key.
    modules: HashMap<String, Imports<'a>>,
    /// Aliases that rename (`use a::P as Q` -> `Q`): the only names no
    /// struct has that may still lead to one.
    renames: BTreeSet<&'a str>,
}

/// The imports of every Rust module of one version.
fn imports<'a, 'c>(
    files: impl Iterator<Item = (&'c RustFile<'c>, &'c Collected<'a>)>,
) -> Imported<'a>
where
    'a: 'c,
{
    let mut out = Imported::default();
    for (file, c) in files {
        for u in &c.uses {
            if u.path.last() != Some(&u.alias) {
                out.renames.insert(u.alias);
            }
            let e = out.modules.entry(file.module(&u.scope)).or_default();
            e.named.push((u.alias, u.path.clone(), u.block.is_some()));
        }
        for g in &c.globs {
            let e = out.modules.entry(file.module(&g.scope)).or_default();
            e.globs.push((g.path.clone(), g.block.is_some()));
        }
    }
    out
}

/// How many (module, name) steps one literal's resolution may take through
/// re-exports and globs; past it the literal is left unresolved.
const MAX_STEPS: usize = 64;

/// Resolves literals to the module of their type (see the module docs).
struct Resolver<'r> {
    /// Rust struct name -> every module that declares one, in any version.
    declared: &'r HashMap<&'r str, BTreeSet<String>>,
    /// The key of every module the merge shows to exist (see
    /// [`Resolver::through_alias`]).
    modules: &'r HashSet<String>,
    /// (name, crate) of each crate of the merge.
    crates: &'r [(&'r str, &'r str)],
    /// For enum variants: skip `use`s in a function's block, which no other
    /// module sees; don't read a plain path from the crate root; and give up
    /// on a name that two `use`s of one module bind differently.
    strict: bool,
}

/// The state of one literal's resolution through imports.
struct Search<'a> {
    /// (module key, name) pairs already looked up.
    seen: BTreeSet<(String, &'a str)>,
    /// The (module key, name) of each struct the literal may mean.
    hits: BTreeSet<(String, &'a str)>,
    /// Ran past [`MAX_STEPS`], or (strict) met a name bound twice: the hits
    /// may be incomplete.
    overflow: bool,
}

/// Resolves literals to structs and to enum variants.
struct Resolvers<'r> {
    structs: Resolver<'r>,
    /// Its `declared` holds the variants, each in its enum as a module.
    variants: Resolver<'r>,
    /// The name of every enum of the merge, in any version.
    enums: HashSet<&'r str>,
}

impl Resolvers<'_> {
    /// Set `module` (and, through a `use` alias, `name`) of each literal of
    /// `c`, one version of `file`; `imports` are that version's imports of
    /// every Rust module of the merge.
    fn resolve<'a>(
        &self,
        fam: Family,
        file: &RustFile<'a>,
        c: &mut Collected<'a>,
        imports: &Imported<'a>,
    ) {
        let Collected {
            literals,
            uses,
            globs,
            types,
            ..
        } = c;
        for l in literals.iter_mut() {
            if fam != Family::Rust {
                l.module = Some(String::new());
                continue;
            }
            let found = self
                .variant(file, uses, globs, types, imports, l)
                .or_else(|| self.structure(file, uses, imports, l));
            if let Some((module, name)) = found {
                l.module = Some(module);
                l.name = name;
            }
        }
    }

    /// The enum (as a module) and variant `l` is a literal of.
    fn variant<'a>(
        &self,
        file: &RustFile<'a>,
        uses: &[Use<'a>],
        globs: &[Glob<'a>],
        types: &[(String, &'a str)],
        imports: &Imported<'a>,
        l: &Literal<'a>,
    ) -> Option<(String, &'a str)> {
        if self.enums.is_empty() {
            return None;
        }
        let first = l.first();
        let mut bound = uses
            .iter()
            .filter(|u| u.alias == first && sees(l, &u.scope, &u.block));
        let bind = bound.next();
        let declared = types
            .iter()
            .filter(|(scope, name)| *scope == l.scope && *name == first)
            .count();
        // One meaning of the first segment, or none in this module.
        if bind.is_some_and(|b| declared > 0 || bound.any(|u| u.path != b.path)) || declared > 1 {
            return None;
        }
        // A block's glob import may bring in the name, before the module's.
        if bind.is_none()
            && !matches!(first, "crate" | "self" | "super")
            && globs
                .iter()
                .any(|g| g.block.is_some() && sees(l, &g.scope, &g.block))
        {
            return None;
        }
        let (segs, name) = l.expand(bind)?;
        if segs.is_empty() {
            return None; // A bare name no `use` binds.
        }
        let known = self.variants.declared.contains_key(name) || imports.renames.contains(name);
        known
            .then(|| self.variants.search(file, imports, l, &segs, name))
            .flatten()
    }

    /// The module and name of the struct `l` is a literal of.
    fn structure<'a>(
        &self,
        file: &RustFile<'a>,
        uses: &[Use<'a>],
        imports: &Imported<'a>,
        l: &Literal<'a>,
    ) -> Option<(String, &'a str)> {
        if l.in_macro {
            return None;
        }
        let first = l.first();
        let bind = uses.iter().find(|u| u.scope == l.scope && u.alias == first);
        let (segs, name) = l.expand(bind)?;
        // `E::P { .. }` is a variant of an enum, not a struct `P`; an enum from
        // outside the merge shows by its case, or its type arguments.
        let is_type = |s: &&str| {
            self.enums.contains(s) || s.starts_with(char::is_uppercase) || s.ends_with('>')
        };
        if segs.last().is_some_and(is_type) {
            return None;
        }
        self.structs.rust(file, imports, l, &segs, name)
    }
}

impl Resolver<'_> {
    fn rust<'a>(
        &self,
        file: &RustFile<'a>,
        imports: &Imported<'a>,
        l: &Literal<'a>,
        segs: &[&'a str],
        name: &'a str,
    ) -> Option<(String, &'a str)> {
        match self.declared.get(name) {
            // One module declares the name: match by name, as Go and
            // TypeScript do.
            Some(found) if found.len() == 1 => return Some((found.first()?.clone(), name)),
            // No struct of this name, and no import renames one to it.
            None if !imports.renames.contains(name) => return None,
            _ => {}
        }
        self.search(file, imports, l, segs, name)
    }

    /// The one type `segs::name`, written at literal `l`, leads to.
    fn search<'a>(
        &self,
        file: &RustFile<'a>,
        imports: &Imported<'a>,
        l: &Literal<'a>,
        segs: &[&'a str],
        name: &'a str,
    ) -> Option<(String, &'a str)> {
        let mut cur = file.module.clone();
        cur.extend(l.scope.split("::").filter(|s| !s.is_empty()));
        let mut search = Search {
            seen: BTreeSet::new(),
            hits: BTreeSet::new(),
            overflow: false,
        };
        for (krate, module) in self.targets(&file.krate, &cur, segs)? {
            self.lookup(&krate, &module, name, imports, &mut search);
        }
        if search.overflow || search.hits.len() != 1 {
            return None;
        }
        search.hits.pop_first()
    }

    /// The modules a path `segs` written in module `cur` of crate `krate`
    /// may name, as (crate, module path): the module itself for an empty
    /// path; `crate::`, `self::` and `super::` paths; and for a plain first
    /// segment a child module, another crate of the merge, or (2015 paths)
    /// a module from the crate root, unless `strict`. `None` past the crate
    /// root.
    fn targets<'a>(
        &self,
        krate: &str,
        cur: &[&'a str],
        segs: &[&'a str],
    ) -> Option<Vec<(String, Vec<&'a str>)>> {
        let here = |m: Vec<&'a str>| (krate.to_string(), m);
        Some(match segs.first().copied() {
            None => vec![here(cur.to_vec())],
            Some("crate") => vec![here(segs[1..].to_vec())],
            Some("self") => vec![here([cur, &segs[1..]].concat())],
            Some("super") => {
                let ups = segs.iter().take_while(|s| **s == "super").count();
                let keep = cur.len().checked_sub(ups)?;
                vec![here([&cur[..keep], &segs[ups..]].concat())]
            }
            Some(first) => {
                let mut out = vec![here([cur, segs].concat())];
                for (n, k) in self.crates {
                    if *n == first {
                        out.push((k.to_string(), segs[1..].to_vec()));
                    }
                }
                if !self.strict {
                    out.push(here(segs.to_vec()));
                }
                out
            }
        })
    }

    /// Add to `search` the structs that `name` means in module `module` of
    /// crate `krate`: the module's own struct of that name; else what an
    /// explicit `use` of that name (a `pub use` re-export, or a private one
    /// a child module reaches) means; else what each glob import brings in.
    /// An explicit `use` shadows globs, as in Rust; one that resolves
    /// nowhere (another crate's type) adds nothing, so the literal stays
    /// unresolved.
    fn lookup<'a>(
        &self,
        krate: &str,
        module: &[&str],
        name: &'a str,
        imports: &Imported<'a>,
        search: &mut Search<'a>,
    ) {
        let key = module_key(krate, module);
        if self.declared.get(name).is_some_and(|d| d.contains(&key)) {
            search.hits.insert((key, name));
            return;
        }
        if search.seen.len() >= MAX_STEPS {
            search.overflow = true;
            return;
        }
        if !search.seen.insert((key.clone(), name)) {
            return; // A cycle of imports (`use super::*` both ways).
        }
        let Some(imp) = imports.modules.get(&key) else {
            // No module of the merge has this path: it may run through a
            // `use` of a module (`pub use a as b;` makes `b::P` mean `a::P`).
            return self.through_alias(krate, module, name, imports, search);
        };
        let mut named = imp
            .named
            .iter()
            .filter(|(alias, _, block)| *alias == name && !(self.strict && *block))
            .peekable();
        if let Some((_, first, _)) = named.peek() {
            for (_, path, _) in named {
                search.overflow |= self.strict && path != first;
                let Some((target, segs)) = path.split_last() else {
                    continue;
                };
                // A `use` of a path past the crate root resolves nowhere.
                for (k, m) in self.targets(krate, module, segs).unwrap_or_default() {
                    self.lookup(&k, &m, target, imports, search);
                }
            }
            return;
        }
        for (path, block) in &imp.globs {
            if self.strict && *block {
                continue;
            }
            for (k, m) in self.targets(krate, module, path).unwrap_or_default() {
                self.lookup(&k, &m, name, imports, search);
            }
        }
    }

    /// Look `name` up in `module` read through a `use` of a module: the
    /// deepest segment that its parent module binds with a `use`
    /// (`pub use a as b;` or `use crate::a;` in the parent) is replaced by
    /// the module that `use` names, and the rest of the path is kept
    /// (`b::c::P` -> `a::c::P`). In valid Rust a module and a `use` of the
    /// same name can't share a parent, so a module path that has imports of
    /// its own never gets here. Where the parent binds no such `use`, the
    /// segment may be a module its glob imports bring in (`use a::*;`
    /// makes `b::P` mean `a::b::P`), unless the parent has a module of
    /// that name of its own, which shadows globs: each glob is followed
    /// (`a::b::c::P`), and two that lead to different structs leave the
    /// literal unresolved.
    fn through_alias<'a>(
        &self,
        krate: &str,
        module: &[&str],
        name: &'a str,
        imports: &Imported<'a>,
        search: &mut Search<'a>,
    ) {
        for j in (0..module.len()).rev() {
            let Some(imp) = imports.modules.get(&module_key(krate, &module[..j])) else {
                continue;
            };
            let mut bound = false;
            let mut first = None;
            for (alias, path, block) in &imp.named {
                if *alias != module[j] || self.strict && *block {
                    continue;
                }
                bound = true;
                search.overflow |= self.strict && first.get_or_insert(path) != &path;
                for (k, mut m) in self.targets(krate, &module[..j], path).unwrap_or_default() {
                    m.extend_from_slice(&module[j + 1..]);
                    self.lookup(&k, &m, name, imports, search);
                }
            }
            if !bound && !self.modules.contains(&module_key(krate, &module[..=j])) {
                for (path, block) in &imp.globs {
                    if self.strict && *block {
                        continue;
                    }
                    // A glob read through the segment itself
                    // (`use b::*;`) can't be what brings that segment in.
                    if path.iter().find(|s| **s != "self") == Some(&module[j]) {
                        continue;
                    }
                    bound = true;
                    for (k, mut m) in self.targets(krate, &module[..j], path).unwrap_or_default() {
                        m.extend_from_slice(&module[j..]);
                        self.lookup(&k, &m, name, imports, search);
                    }
                }
            }
            if bound {
                return;
            }
        }
    }
}

// ------------------------------------------------------------------- Go

fn go_node<'a>(node: Node, src: &'a str, out: &mut Collected<'a>) {
    match node.kind() {
        "package_clause" => out.package = go_inner(node).and_then(|n| text(n, src)),
        "import_declaration" => out.go_imports.extend(go_imports(&[node], src)),
        "type_alias" => {
            if let Some(name) = node.child_by_field_name("name").and_then(|n| text(n, src)) {
                out.go_types.push((name, GoDecl::Other));
            }
        }
        // `func F[Ts any]`: the name is another type in there.
        "type_parameter_declaration" => {
            let mut c = node.walk();
            let names = node.children_by_field_name("name", &mut c);
            out.go_types
                .extend(names.filter_map(|n| Some((text(n, src)?, GoDecl::Other))));
        }
        "method_declaration" => {
            let receiver = node.child_by_field_name("receiver");
            for name in receiver.map_or(Vec::new(), |r| go_receiver_params(r, src)) {
                out.go_types.push((name, GoDecl::Other));
            }
        }
        "type_spec" => {
            let (Some(name), Some(ty)) = (
                node.child_by_field_name("name").and_then(|n| text(n, src)),
                node.child_by_field_name("type"),
            ) else {
                return;
            };
            out.go_types.push((name, go_decl(node, ty, src)));
            if ty.kind() != "struct_type" {
                return;
            }
            let mut fields = Vec::new();
            let mut c = ty.walk();
            for list in ty.named_children(&mut c) {
                if list.kind() != "field_declaration_list" {
                    continue;
                }
                for f in go_struct_members(list, src) {
                    if let (true, Some((None, embedded))) = (f.embedded, go_field_type(&f, src)) {
                        out.embeds.push((name, embedded));
                    }
                    match f.name {
                        Some(n) => fields.push(n),
                        None => {
                            return declare(&mut out.shapes, (String::new(), name), Shape::Unknown)
                        }
                    }
                }
            }
            // Keyed Go literals may omit any field: nothing is required.
            declare(
                &mut out.shapes,
                (String::new(), name),
                known(fields, BTreeSet::new()),
            );
        }
        "composite_literal" => {
            let (Some(ty), Some(body)) = (
                node.child_by_field_name("type"),
                node.child_by_field_name("body"),
            ) else {
                return;
            };
            go_literals(ty, body, src, out);
        }
        _ => {}
    }
}

/// Record the literal of type `ty` with `body` or, if `ty` is a slice, array
/// or map, the literals in it that leave out their type (`[]P{{1, 2}}`). The
/// tree walk never sees those as literals, and visits the typed ones itself.
fn go_literals<'t, 'a>(ty: Node<'t>, body: Node<'t>, src: &'a str, out: &mut Collected<'a>) {
    // Iterative: deep nesting must not overflow the stack.
    let mut work = vec![(ty, body)];
    while let Some((ty, body)) = work.pop() {
        if let Some(name) = go_type_name(ty, src) {
            out.literals.push(go_literal(name, body, src));
            go_elided(ty, name, body, src, out);
            continue;
        }
        let (key_ty, elem_ty) = match ty.kind() {
            "slice_type" | "array_type" | "implicit_length_array_type" => {
                (None, ty.child_by_field_name("element"))
            }
            "map_type" => (
                ty.child_by_field_name("key"),
                ty.child_by_field_name("value"),
            ),
            _ => continue,
        };
        let key_ty = key_ty.and_then(go_elided_type);
        let elem_ty = elem_ty.and_then(go_elided_type);
        let mut push = |ty: Option<Node<'t>>, element: Option<Node<'t>>| {
            let (Some(ty), Some(element)) = (ty, element) else {
                return;
            };
            let mut c = element.walk();
            let inner = element
                .named_children(&mut c)
                .find(|n| n.kind() == "literal_value");
            if let Some(inner) = inner {
                work.push((ty, inner));
            }
        };
        let mut c = body.walk();
        for e in body.named_children(&mut c) {
            match e.kind() {
                "literal_element" => push(elem_ty, Some(e)),
                "keyed_element" => {
                    push(key_ty, e.child_by_field_name("key"));
                    push(elem_ty, e.child_by_field_name("value"));
                }
                _ => {}
            }
        }
    }
}

/// Record the elements and map values without a type in `body`, a literal of
/// the type `ty` (`name` or `pkg.name`, not a generic one), and those in them in
/// turn: literals of a type only its declaration tells. The tree walk visits the
/// typed ones, and what is in them, itself.
fn go_elided<'a>(ty: Node, name: &'a str, body: Node, src: &'a str, out: &mut Collected<'a>) {
    let qualifier = match ty.kind() {
        "type_identifier" => None,
        "qualified_type" => match ty.child_by_field_name("package") {
            Some(package) => text(package, src),
            None => return,
        },
        _ => return,
    };
    let Some(written) = text(ty, src) else { return };
    // Iterative: deep nesting must not overflow the stack. Each literal comes
    // with the depth of its elements and its own index in `out.elided`.
    let mut work = vec![(body, 1, None)];
    while let Some((body, depth, parent)) = work.pop() {
        let mut c = body.walk();
        for e in body.named_children(&mut c) {
            let element = match e.kind() {
                "literal_element" => Some(e),
                "keyed_element" => e.child_by_field_name("value"),
                _ => None,
            };
            let Some(element) = element else { continue };
            let mut c = element.walk();
            let inner = element
                .named_children(&mut c)
                .find(|n| n.kind() == "literal_value");
            let Some(inner) = inner else { continue };
            // A struct's literal can't hold one without a type: if `parent` is
            // one, it never compiled.
            if let Some(parent) = parent.and_then(|p: usize| out.elided.get_mut(p)) {
                parent.literal.open = true;
            }
            work.push((inner, depth + 1, Some(out.elided.len())));
            out.elided.push(GoElided {
                qualifier,
                name,
                written,
                depth,
                literal: go_literal("", inner, src),
            });
        }
    }
}

/// Read the keys or values of a literal of the struct `name`.
fn go_literal<'a>(name: &'a str, body: Node, src: &'a str) -> Literal<'a> {
    let mut keys = BTreeSet::new();
    let mut values = 0;
    let mut open = false;
    let mut c = body.walk();
    for e in body.named_children(&mut c) {
        match e.kind() {
            "keyed_element" => {
                let key = e
                    .child_by_field_name("key")
                    .or_else(|| e.named_child(0))
                    .and_then(|k| text(k, src))
                    .map(str::trim);
                match key {
                    Some(k) if is_ident(k) => {
                        keys.insert(k);
                    }
                    _ => open = true,
                }
            }
            "literal_element" => values += 1,
            "comment" => {}
            _ => open = true,
        }
    }
    let positional = match (values, keys.is_empty()) {
        (0, _) => None,
        (n, true) => Some(n),
        _ => {
            open = true; // Mixed: not valid Go.
            None
        }
    };
    Literal {
        name,
        keys,
        positional,
        open,
        ..Literal::default()
    }
}

/// The type of a literal that leaves it out, where the element type is `ty`:
/// `P` for `P` and for `*P` (Go reads `{..}` as `&P{..}`), but not for `**P`.
fn go_elided_type(ty: Node) -> Option<Node> {
    let ty = go_unparen(ty)?;
    if ty.kind() == "pointer_type" {
        return go_unparen(go_inner(ty)?);
    }
    Some(ty)
}

fn go_unparen(mut ty: Node) -> Option<Node> {
    while ty.kind() == "parenthesized_type" {
        ty = go_inner(ty)?;
    }
    Some(ty)
}

/// The first named child that isn't a comment.
fn go_inner(ty: Node) -> Option<Node> {
    let mut c = ty.walk();
    let inner = ty.named_children(&mut c).find(|n| n.kind() != "comment");
    inner
}

/// One field of a Go struct, as [`go_struct_members`] reads it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct GoField<'t, 's> {
    /// The `field_declaration` (shared by every name it declares).
    pub(crate) node: Node<'t>,
    /// The field's name; an embedded field is named after its type
    /// (`*pkg.T[X]` -> `T`). `None` if that type has no plain name.
    pub(crate) name: Option<&'s str>,
    /// Embedded (`pkg.T` without a field name).
    pub(crate) embedded: bool,
}

/// The fields of a Go `field_declaration_list`, one entry per name (`A, B
/// int` is two). The shared reader of the fields check and the heads-up
/// contracts (`headsup::contract`).
pub(crate) fn go_struct_members<'t, 's>(list: Node<'t>, src: &'s str) -> Vec<GoField<'t, 's>> {
    let mut out = Vec::new();
    let mut c = list.walk();
    for f in list.named_children(&mut c) {
        if f.kind() != "field_declaration" {
            continue;
        }
        let before = out.len();
        let mut c = f.walk();
        out.extend(f.children_by_field_name("name", &mut c).map(|n| GoField {
            node: f,
            name: text(n, src),
            embedded: false,
        }));
        if out.len() == before {
            out.push(GoField {
                node: f,
                name: f
                    .child_by_field_name("type")
                    .and_then(|t| go_embedded_name(t, src)),
                embedded: true,
            });
        }
    }
    out
}

/// What a declaration of a Go type name declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GoDecl<'a> {
    /// A struct, declared at the top level and not generic.
    Struct,
    /// Likewise, a slice, array or map of this type of the package, or of
    /// pointers to it, and how many of them are around the type: 1 for `[]T`,
    /// 2 for `[][]T` and `map[K][]T`.
    Container(&'a str, usize),
    /// Anything else.
    Other,
}

/// What the `type_spec` at `spec` declares, where `ty` is its type.
fn go_decl<'a>(spec: Node, ty: Node, src: &'a str) -> GoDecl<'a> {
    let top = spec
        .parent()
        .filter(|p| p.kind() == "type_declaration")
        .and_then(|p| p.parent())
        .is_some_and(|p| p.kind() == "source_file");
    if !top || spec.child_by_field_name("type_parameters").is_some() {
        return GoDecl::Other;
    }
    go_container(ty, src).unwrap_or(GoDecl::Other)
}

/// What a type declared as `ty` is; `None` for [`GoDecl::Other`].
fn go_container<'a>(ty: Node, src: &'a str) -> Option<GoDecl<'a>> {
    let mut ty = go_unparen(ty)?;
    if ty.kind() == "struct_type" {
        return Some(GoDecl::Struct);
    }
    let mut depth = 0;
    loop {
        let element = match ty.kind() {
            "slice_type" | "array_type" => ty.child_by_field_name("element"),
            "map_type" => ty.child_by_field_name("value"),
            _ => break,
        };
        ty = go_unparen(element?)?;
        depth += 1;
    }
    // A pointer ends the loop, so one to another container is not followed.
    let element = go_elided_type(ty)?;
    if depth == 0 || element.kind() != "type_identifier" {
        return None;
    }
    Some(GoDecl::Container(text(element, src)?, depth))
}

/// The type parameters that a method's `receiver` names: `P` in `(l *L[P])`.
fn go_receiver_params<'a>(receiver: Node, src: &'a str) -> Vec<&'a str> {
    let mut out = Vec::new();
    if !text(receiver, src).is_some_and(|t| t.contains('[')) {
        return out;
    }
    let mut work = vec![receiver];
    while let Some(n) = work.pop() {
        if n.kind() == "type_identifier" {
            out.extend(text(n, src)); // The receiver's own type does no harm.
        }
        work.extend(go_children(n));
    }
    out
}

/// Turn the elements that a literal of a named container type (`type Ts []T`,
/// then `Ts{{1, 2}}` or, in another package, `pkg.Ts{{1, 2}}`) writes without
/// their type, as deep as `T` is in `Ts`, into literals of `T`, in every
/// version, for each `T` in `changed`. The module docs list the conditions;
/// where one fails, the elements stay unread.
fn go_follow_containers<'a>(
    scanned: &mut [(&FileAnalysis<'a>, Family, [Collected<'a>; 3])],
    merged: &mut [Collected<'a>],
    changed: &BTreeMap<Key<'a>, (MergeSide, Shape<'a>, Shape<'a>)>,
) {
    if !changed.keys().any(|(fam, ..)| *fam == Family::Go)
        || merged.iter().all(|c| c.elided.is_empty())
    {
        return;
    }
    // Every declaration of each type, with its file, per version.
    let mut decls: [HashMap<GoType, Vec<(usize, GoDecl)>>; 4] = Default::default();
    // Every package that can be imported, in any version.
    let mut packages: BTreeSet<GoPackage<'a>> = BTreeSet::new();
    for (i, ((f, fam, row), m)) in scanned.iter().zip(&*merged).enumerate() {
        if *fam != Family::Go {
            continue;
        }
        let Some(path) = f.path else { return };
        for (decls, c) in decls.iter_mut().zip(row.iter().chain([m])) {
            let Some(package) = c.package else {
                if c.go_types.is_empty() {
                    continue; // No such file in this version.
                }
                return;
            };
            if !package.ends_with("_test") {
                packages.insert((go_dir(path), package));
            }
            for (name, decl) in &c.go_types {
                let ty = ((go_dir(path), package), *name);
                decls.entry(ty).or_default().push((i, *decl));
            }
        }
    }
    let mut known: HashMap<usize, bool> = HashMap::new();
    let mut constrained = |i: usize| {
        *known
            .entry(i)
            .or_insert_with(|| scanned.get(i).map_or(true, |(f, ..)| go_constrained(f)))
    };
    // Each container type to follow, the type of its elements, and their depth.
    let mut follow: HashMap<GoType, (&'a str, usize)> = HashMap::new();
    let [_, ours, theirs, result] = &decls;
    for (ty, found) in result {
        let [(_, decl @ GoDecl::Container(element, depth))] = found.as_slice() else {
            continue;
        };
        let Some((side, ..)) = changed.get(&(Family::Go, String::new(), *element)) else {
            continue;
        };
        let user = match side {
            MergeSide::Ours => theirs,
            MergeSide::Theirs => ours,
        };
        let element_ty = (ty.0, *element);
        let clear = user.contains_key(ty)
            && decls.iter().all(|d| {
                let container = d.get(ty).map_or(&[][..], Vec::as_slice);
                let element = d.get(&element_ty).map_or(&[][..], Vec::as_slice);
                matches!(element, [(_, GoDecl::Struct)])
                    && container.len() < 2
                    && container.iter().all(|(_, d)| d == decl)
            });
        // Last: it reads the text of the files.
        if clear
            && !decls
                .iter()
                .flat_map(|d| [d.get(ty), d.get(&element_ty)])
                .flatten()
                .flatten()
                .any(|(file, _)| constrained(*file))
        {
            follow.insert(*ty, (*element, *depth));
        }
    }
    if follow.is_empty() {
        return;
    }
    for ((f, _, row), m) in scanned.iter_mut().zip(merged) {
        let Some(path) = f.path else { continue };
        let mut skip = None;
        for c in row.iter_mut().chain([m]) {
            let Some(package) = c.package else { continue };
            let own = (go_dir(path), package);
            // What each qualifier of this version of the file stands for.
            let mut targets: HashMap<&str, Option<GoPackage>> = HashMap::new();
            for elided in std::mem::take(&mut c.elided) {
                let GoElided { name, literal, .. } = elided;
                let target = match elided.qualifier {
                    None => Some(own),
                    Some(q) => targets
                        .entry(q)
                        .or_insert_with(|| go_import_target(&packages, &c.go_imports, q))
                        .filter(|target| *target != own && go_exported(name)),
                };
                let followed = target.and_then(|package| follow.get(&(package, name)));
                let Some(&(element, depth)) = followed else {
                    continue;
                };
                if elided.depth != depth {
                    continue; // A container in between, or not valid Go.
                }
                if elided.qualifier.is_some() && !go_may_set(&literal, element, changed) {
                    continue;
                }
                if *skip.get_or_insert_with(|| go_constrained(f)) {
                    continue;
                }
                c.literals.push(Literal {
                    name: element,
                    module: Some(String::new()),
                    container: Some(elided.written),
                    ..literal
                });
            }
        }
    }
}

/// The package of the merge that `qualifier` stands for in a file with these
/// `imports`: the import path is a module's path and then the package's
/// directory, and could lead to no other package of `packages`.
fn go_import_target<'a>(
    packages: &BTreeSet<GoPackage<'a>>,
    imports: &[GoImport<'a>],
    qualifier: &str,
) -> Option<GoPackage<'a>> {
    // What is left of `path` before its last whole elements `end`.
    fn before<'p>(path: &'p str, end: &str) -> Option<&'p str> {
        let rest = path.strip_suffix(end)?;
        (rest.is_empty() || rest.ends_with('/')).then_some(rest)
    }
    imports.iter().find_map(|(alias, path)| {
        // `vendor/t/a` may be what `t/a` means.
        let mut found = packages.iter().filter(|(dir, _)| {
            !dir.is_empty() && (before(path, dir).is_some() || before(dir, path).is_some())
        });
        let target = *found.next()?;
        // A path that is only the directory may be one of Go's own packages.
        let in_module = before(path, target.0).is_some_and(|module| !module.is_empty());
        (found.next().is_none() && in_module && alias.unwrap_or(target.1) == qualifier)
            .then_some(target)
    })
}

/// Whether another package can use the Go name.
fn go_exported(name: &str) -> bool {
    name.starts_with(char::is_uppercase)
}

/// Whether another package than that of the struct `name` could write
/// `literal` for its old fields: it can't set an unexported field.
fn go_may_set(
    literal: &Literal,
    name: &str,
    changed: &BTreeMap<Key, (MergeSide, Shape, Shape)>,
) -> bool {
    let key = (Family::Go, String::new(), name);
    let Some((_, Shape::Known { fields, .. }, _)) = changed.get(&key) else {
        return false;
    };
    match literal.positional {
        Some(_) => fields.iter().all(|f| go_exported(f)),
        None => literal.keys.iter().all(|k| go_exported(k)),
    }
}

/// The directory of the file at `path`.
fn go_dir(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

fn go_type_name<'a>(ty: Node, src: &'a str) -> Option<&'a str> {
    match ty.kind() {
        "type_identifier" => text(ty, src),
        "qualified_type" => text(ty.child_by_field_name("name")?, src),
        "generic_type" => go_type_name(ty.child_by_field_name("type")?, src),
        _ => None,
    }
}

/// `*pkg.T[X]` -> `T`.
fn go_embedded_name<'a>(mut ty: Node, src: &'a str) -> Option<&'a str> {
    while ty.kind() == "pointer_type" {
        ty = ty.named_child(0)?;
    }
    go_type_name(ty, src)
}

fn is_ident(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with(|c: char| c.is_ascii_digit())
        && s.chars().all(|c| c.is_alphanumeric() || c == '_')
}

// ------------------------------------------------- Go: a lost embedded lock

/// The methods of `sync.RWMutex`; the first three are those of `sync.Mutex`.
const GO_LOCKS: &[&str] = &[
    "Lock", "Unlock", "TryLock", "RLock", "RUnlock", "TryRLock", "RLocker",
];

/// `GOOS` and `GOARCH` values that constrain a file by its name
/// (`x_linux.go`), from Go's `internal/syslist`.
const GO_PLATFORMS: &str = "aix android darwin dragonfly freebsd hurd illumos ios js linux nacl \
    netbsd openbsd plan9 solaris wasip1 windows zos 386 amd64 amd64p32 arm armbe arm64 arm64be \
    loong64 mips mipsle mips64 mips64le mips64p32 mips64p32le ppc ppc64 ppc64le riscv riscv64 \
    s390 s390x sparc sparc64 wasm";

/// A Go package of the merge: its directory and its `package` clause's name.
type GoPackage<'a> = (&'a str, &'a str);

/// A type of the merge: its package and its name.
type GoType<'a> = (GoPackage<'a>, &'a str);

/// The lock a struct embeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GoLock {
    None,
    Mutex,
    RwMutex,
}

impl GoLock {
    fn methods(self) -> &'static [&'static str] {
        match self {
            GoLock::None => &[],
            GoLock::Mutex => GO_LOCKS.get(..3).unwrap_or_default(),
            GoLock::RwMutex => GO_LOCKS,
        }
    }
}

/// A use `v.Lock` in a function where `v` is a parameter or the receiver.
#[derive(Debug)]
struct GoLockUse<'a> {
    file: usize,
    /// The type of `v`.
    ty: GoType<'a>,
    method: &'a str,
}

/// The type of a parameter: its package as written, if any, and its name.
type GoParamType<'a> = (Option<&'a str>, &'a str);

/// What one version of the merge's Go files says about embedded locks. Files
/// are indices.
#[derive(Debug, Default)]
struct GoLocks<'a> {
    packages: BTreeSet<GoPackage<'a>>,
    /// Every top-level declaration of a type, with the lock it embeds: `None`
    /// if it is not a plain struct, embeds something else, or has a field
    /// named like a lock method.
    types: BTreeMap<GoType<'a>, Vec<(usize, Option<GoLock>)>>,
    /// The receivers, as written, of the methods named like a lock method.
    receivers: Vec<(GoPackage<'a>, &'a str)>,
    uses: Vec<GoLockUse<'a>>,
}

impl<'a> GoLocks<'a> {
    /// Version `v` of `files`; `None` if a file can't be read.
    fn collect(files: &[&FileAnalysis<'a>], v: usize) -> Option<Self> {
        let mut out = Self::default();
        // Resolved once every package is known.
        let mut uses: Vec<(usize, GoPackage<'a>, GoParamType<'a>, &'a str)> = Vec::new();
        let mut imports = BTreeMap::new();
        for (i, f) in files.iter().enumerate() {
            let (path, src) = (f.path?, f.src[v]);
            let tree = f.tree(v)?;
            let decls = go_children(tree.root_node());
            let Some(name) = decls
                .iter()
                .find(|n| n.kind() == "package_clause")
                .and_then(|&n| text(go_inner(n)?, src))
            else {
                continue; // No such file in this version.
            };
            let package = (go_dir(path), name);
            out.packages.insert(package);
            let imported = go_imports(&decls, src);
            let has_sync = imported.contains(&(None, "sync"));
            // A dot import may bring in any type name.
            let dot = imported.iter().any(|(alias, _)| *alias == Some("."));
            for decl in decls {
                match decl.kind() {
                    "type_declaration" => {
                        for spec in go_children(decl) {
                            let name = spec.child_by_field_name("name");
                            if let Some(name) = name.and_then(|n| text(n, src)) {
                                let lock = go_embedded_lock(spec, has_sync, src);
                                out.types
                                    .entry((package, name))
                                    .or_default()
                                    .push((i, lock));
                            }
                        }
                    }
                    "function_declaration" | "method_declaration" => {
                        let field = |name| text(decl.child_by_field_name(name)?, src);
                        if let Some(receiver) = field("receiver") {
                            if field("name").is_some_and(|n| GO_LOCKS.contains(&n)) {
                                out.receivers.push((package, receiver));
                            }
                        }
                        let found = go_lock_uses(decl, src);
                        uses.extend(
                            found
                                .into_iter()
                                .filter(|((qualifier, _), _)| qualifier.is_some() || !dot)
                                .map(|(ty, method)| (i, package, ty, method)),
                        );
                    }
                    _ => {}
                }
            }
            imports.insert(i, imported);
        }
        for (file, own, (qualifier, name), method) in uses {
            let package = match qualifier {
                None => Some(own),
                Some(q) => imports.get(&file).and_then(|i| out.imported(i, q)),
            };
            if let Some(package) = package {
                let ty = (package, name);
                out.uses.push(GoLockUse { file, ty, method });
            }
        }
        Some(out)
    }

    /// The package of the merge that `name` stands for in a file with these
    /// `imports`: its directory is a whole-element suffix, of two elements or
    /// more, of the import path, and no other directory is.
    fn imported(&self, imports: &[GoImport<'a>], name: &str) -> Option<GoPackage<'a>> {
        imports.iter().find_map(|(alias, path)| {
            let mut targets = self.packages.iter().filter(|(dir, package)| {
                dir.contains('/')
                    && !package.ends_with("_test")
                    && path
                        .strip_suffix(dir)
                        .is_some_and(|rest| rest.is_empty() || rest.ends_with('/'))
            });
            let target = *targets.next()?;
            (targets.next().is_none() && alias.unwrap_or(target.1) == name).then_some(target)
        })
    }

    /// The file of the only declaration of `ty`, if it can be read, and the
    /// lock it embeds.
    fn lock(&self, ty: &GoType<'a>) -> Option<(usize, GoLock)> {
        match self.types.get(ty)?.as_slice() {
            [(file, lock)] => Some((*file, (*lock)?)),
            _ => None,
        }
    }

    /// Whether a method named like a lock method may be declared on `ty`.
    fn declares_method(&self, ty: &GoType<'a>) -> bool {
        self.receivers
            .iter()
            .any(|(package, receiver)| *package == ty.0 && mentions(receiver, ty.1))
    }

    /// The lock methods that `file` uses on `ty`.
    fn used(&self, file: usize, ty: &GoType<'a>) -> BTreeSet<&'a str> {
        self.uses
            .iter()
            .filter(|u| u.file == file && u.ty == *ty)
            .map(|u| u.method)
            .collect()
    }
}

/// Report uses of `Lock` and the like on a Go struct whose embedded
/// `sync.Mutex` or `sync.RWMutex` the other side removed (see the module
/// docs). `None`: unknown, nothing to report.
fn go_lost_embeds(files: &[FileAnalysis], out: &mut Vec<Finding>) -> Option<()> {
    let files: Vec<&FileAnalysis> = files
        .iter()
        .filter(|f| f.lang == Language::Go && f.path.is_some())
        .collect();
    let any_has = |v: usize, word: &str| files.iter().any(|f| f.src[v].contains(word));
    if !any_has(BASE, "sync.") || !any_has(MERGED, "ock") {
        return None;
    }
    // A file that can't be read may declare anything.
    if !files.iter().all(|f| (0..4).all(|v| f.tree_ok(v))) {
        return None;
    }
    // The other versions are only read when the merge lost an embedded lock.
    let base = GoLocks::collect(&files, BASE)?;
    let mut lost: Vec<_> = base
        .types
        .keys()
        .filter(|ty| base.lock(ty).is_some_and(|(_, l)| l != GoLock::None))
        .collect();
    if lost.is_empty() {
        return None;
    }
    let merged = GoLocks::collect(&files, MERGED)?;
    lost.retain(|ty| {
        merged.lock(ty).is_some_and(|(_, l)| l == GoLock::None)
            && merged.uses.iter().any(|u| u.ty == **ty)
    });
    if lost.is_empty() {
        return None;
    }
    let ours = GoLocks::collect(&files, OURS)?;
    let theirs = GoLocks::collect(&files, THEIRS)?;
    let versions = [&base, &ours, &theirs, &merged];
    for ty in lost {
        let (Some((_, in_ours)), Some((_, in_theirs))) = (ours.lock(ty), theirs.lock(ty)) else {
            continue;
        };
        let (side, lock) = match (in_ours, in_theirs) {
            (GoLock::None, lock) if lock != GoLock::None => (MergeSide::Ours, lock),
            (lock, GoLock::None) if lock != GoLock::None => (MergeSide::Theirs, lock),
            _ => continue,
        };
        let (remover, user) = match side {
            MergeSide::Ours => (&ours, &theirs),
            MergeSide::Theirs => (&theirs, &ours),
        };
        let constrained = |i: usize| files.get(i).map_or(true, |f| go_constrained(f));
        // A remover that still locks it has the methods from somewhere unseen.
        if remover.uses.iter().any(|u| u.ty == *ty)
            || versions.iter().any(|v| v.declares_method(ty))
            || versions
                .iter()
                .filter_map(|v| v.lock(ty))
                .any(|(file, _)| constrained(file))
        {
            continue;
        }
        for (i, f) in files.iter().enumerate() {
            let theirs = user.used(i, ty);
            let methods: Vec<&str> = merged
                .used(i, ty)
                .into_iter()
                .filter(|m| theirs.contains(m) && lock.methods().contains(m))
                .collect();
            let Some(first) = methods.first().filter(|_| !constrained(i)) else {
                continue;
            };
            let name = ty.1;
            let embed = match lock {
                GoLock::RwMutex => "sync.RWMutex",
                _ => "sync.Mutex",
            };
            let list: Vec<String> = methods.iter().map(|m| format!("`{m}`")).collect();
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::BrokenReference,
                symbol: format!("{name}.{first}"),
                side: Some(side),
                message: format!(
                    "{} removed the embedded `{embed}` of `{name}`, but {} uses {} on it, \
                     which the merge kept",
                    side.name(),
                    side.other().name(),
                    list.join(", "),
                ),
            });
        }
    }
    Some(())
}

/// Whether some builds leave the file out, in any version: by a build
/// constraint, or by its name (`x_linux.go`, `_x.go`).
fn go_constrained(f: &FileAnalysis) -> bool {
    let Some(path) = f.path else { return true };
    let name = path.rsplit_once('/').map_or(path, |(_, n)| n);
    let stem = name.strip_suffix(".go").unwrap_or(name);
    let stem = stem.strip_suffix("_test").unwrap_or(stem);
    name.starts_with(['_', '.'])
        || stem
            .rsplit_once('_')
            .is_some_and(|(_, last)| GO_PLATFORMS.split(' ').any(|p| p == last))
        || f.src.iter().flat_map(|s| s.lines()).any(|l| {
            l.trim_start()
                .strip_prefix("//")
                .is_some_and(|l| l.starts_with("go:build") || l.trim_start().starts_with("+build"))
        })
}

/// The named children, without comments.
fn go_children(node: Node) -> Vec<Node> {
    let mut c = node.walk();
    node.named_children(&mut c)
        .filter(|n| n.kind() != "comment")
        .collect()
}

/// An import: its alias (`.` and `_` too), if any, and its path.
type GoImport<'a> = (Option<&'a str>, &'a str);

/// The imports among a file's top-level declarations.
fn go_imports<'a>(decls: &[Node], src: &'a str) -> Vec<GoImport<'a>> {
    decls
        .iter()
        .filter(|n| n.kind() == "import_declaration")
        .flat_map(|&n| go_children(n))
        .flat_map(|n| match n.kind() {
            "import_spec_list" => go_children(n),
            _ => vec![n],
        })
        .filter_map(|spec| {
            let path = text(spec.child_by_field_name("path")?, src)?;
            let alias = spec.child_by_field_name("name").and_then(|n| text(n, src));
            Some((alias, path.trim_matches(['"', '`'])))
        })
        .collect()
}

/// The lock that the type of a `type_spec` embeds (see [`GoLocks::types`]).
/// `has_sync`: the file imports `sync` under its own name.
fn go_embedded_lock(spec: Node, has_sync: bool, src: &str) -> Option<GoLock> {
    let ty = spec.child_by_field_name("type")?;
    let plain = spec.kind() == "type_spec"
        && ty.kind() == "struct_type"
        && spec.child_by_field_name("type_parameters").is_none();
    if !plain {
        return None;
    }
    let mut lock = GoLock::None;
    for list in go_children(ty) {
        for member in go_struct_members(list, src) {
            if member.name.map_or(true, |n| GO_LOCKS.contains(&n)) {
                return None;
            }
            if !member.embedded {
                continue;
            }
            let embedded = member.node.child_by_field_name("type")?;
            let found = match text(embedded, src)? {
                "sync.Mutex" => GoLock::Mutex,
                "sync.RWMutex" => GoLock::RwMutex,
                _ => return None,
            };
            if !has_sync || lock != GoLock::None {
                return None;
            }
            lock = found;
        }
    }
    Some(lock)
}

/// The uses `v.Lock` of a lock method in a top-level function, where `v` is a
/// parameter or the receiver and nothing else in the function has that name:
/// the type of `v`, and the method.
fn go_lock_uses<'a>(function: Node, src: &'a str) -> Vec<(GoParamType<'a>, &'a str)> {
    if go_generic(function, src) || !text(function, src).is_some_and(|t| t.contains("ock")) {
        return Vec::new();
    }
    let types = go_param_types(function, src);
    if types.is_empty() {
        return Vec::new();
    }
    let mut uses = Vec::new();
    let bound = go_bound(function, src, |node| {
        if node.kind() == "selector_expression" {
            uses.extend(go_lock_selector(node, src));
        }
    });
    uses.into_iter()
        .filter(|(v, _)| bound.get(v) == Some(&1))
        .filter_map(|(v, method)| Some((*types.get(v)?, method)))
        .collect()
}

/// Whether a top-level function has type parameters (`func f[T any]`,
/// `func (s *S[T]) f`), which may hide a type.
fn go_generic(function: Node, src: &str) -> bool {
    function.child_by_field_name("type_parameters").is_some()
        || function
            .child_by_field_name("receiver")
            .and_then(|r| text(r, src))
            .is_some_and(|r| r.contains('['))
}

/// The receiver and the parameters of a top-level function, by name, with
/// their types where [`go_param_type`] reads them.
fn go_param_types<'a>(function: Node, src: &'a str) -> HashMap<&'a str, GoParamType<'a>> {
    let mut types: HashMap<&str, GoParamType> = HashMap::new();
    for list in ["receiver", "parameters"] {
        let Some(list) = function.child_by_field_name(list) else {
            continue;
        };
        for param in go_children(list) {
            if param.kind() != "parameter_declaration" {
                continue;
            }
            let ty = param.child_by_field_name("type");
            let Some(ty) = ty.and_then(|t| go_param_type(t, src)) else {
                continue;
            };
            let mut c = param.walk();
            for name in param.children_by_field_name("name", &mut c) {
                types.extend(text(name, src).map(|n| (n, ty)));
            }
        }
    }
    types
}

/// How often a top-level function binds each name, at any depth. `visit` gets
/// every node of the function.
fn go_bound<'t, 'a>(
    function: Node<'t>,
    src: &'a str,
    mut visit: impl FnMut(Node<'t>),
) -> HashMap<&'a str, usize> {
    let mut bound: HashMap<&str, usize> = HashMap::new();
    // Iterative walk: deep trees must not overflow the stack.
    let mut cursor = function.walk();
    loop {
        let node = cursor.node();
        visit(node);
        // What the node binds: identifiers in one of its fields.
        let binder = match node.kind() {
            "parameter_declaration"
            | "variadic_parameter_declaration"
            | "var_spec"
            | "const_spec"
            | "type_spec"
            | "type_alias" => Some("name"),
            "short_var_declaration" | "range_clause" | "receive_statement" => Some("left"),
            "type_switch_statement" => Some("alias"),
            _ => None,
        };
        if let Some(field) = binder {
            let mut c = node.walk();
            for n in node.children_by_field_name(field, &mut c) {
                let names = match n.kind() {
                    "expression_list" => go_children(n),
                    _ => vec![n],
                };
                for name in names.into_iter().filter_map(|n| text(n, src)) {
                    *bound.entry(name).or_default() += 1;
                }
            }
        }
        if cursor.goto_first_child() || cursor.goto_next_sibling() {
            continue;
        }
        loop {
            if !cursor.goto_parent() {
                return bound;
            }
            if cursor.goto_next_sibling() {
                break;
            }
        }
    }
}

/// `v` and the method of a selector `v.Lock`.
fn go_lock_selector<'a>(node: Node, src: &'a str) -> Option<(&'a str, &'a str)> {
    let method = text(node.child_by_field_name("field")?, src)?;
    let operand = node.child_by_field_name("operand")?;
    (operand.kind() == "identifier" && GO_LOCKS.contains(&method))
        .then(|| text(operand, src))?
        .map(|v| (v, method))
}

/// The type of a parameter declared `T`, `*T`, `pkg.T` or `*pkg.T`.
fn go_param_type<'a>(ty: Node, src: &'a str) -> Option<GoParamType<'a>> {
    let mut ty = go_unparen(ty)?;
    if ty.kind() == "pointer_type" {
        ty = go_unparen(go_inner(ty)?)?;
    }
    match ty.kind() {
        "type_identifier" => Some((None, text(ty, src)?)),
        "qualified_type" => Some((
            Some(text(ty.child_by_field_name("package")?, src)?),
            text(ty.child_by_field_name("name")?, src)?,
        )),
        _ => None,
    }
}

// ------------------------------------------------ Go: lost promoted names

/// The type of a struct's field, if [`go_param_type`] reads it.
fn go_field_type<'a>(field: &GoField, src: &'a str) -> Option<GoParamType<'a>> {
    go_param_type(field.node.child_by_field_name("type")?, src)
}

/// An embedded struct that one side alone no longer embeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GoUnembedded<'a> {
    /// `K`.
    outer: GoType<'a>,
    /// `O`, a type of the same package.
    embedded: &'a str,
    side: MergeSide,
}

/// The structs that embed a type of their package in base and on one side,
/// but not on the other, from the path and the collected base, ours and
/// theirs of each Go file.
fn go_unembedded<'a: 'r, 'r>(
    files: impl Iterator<Item = (&'a str, &'r [Collected<'a>; 3])>,
) -> Vec<GoUnembedded<'a>> {
    // By package, not by file: a struct may move between its files.
    let mut embeds: [BTreeSet<(GoType, &str)>; 3] = Default::default();
    for (path, row) in files {
        for (c, set) in row.iter().zip(embeds.iter_mut()) {
            let Some(package) = c.package else { continue };
            let package = (go_dir(path), package);
            set.extend(c.embeds.iter().map(|&(k, o)| ((package, k), o)));
        }
    }
    let [base, ours, theirs] = &embeds;
    base.iter()
        .filter_map(|key| {
            let side = match (ours.contains(key), theirs.contains(key)) {
                (false, true) => MergeSide::Ours,
                (true, false) => MergeSide::Theirs,
                _ => return None,
            };
            Some(GoUnembedded {
                outer: key.0,
                embedded: key.1,
                side,
            })
        })
        .collect()
}

/// What a struct embeds.
#[derive(Debug, PartialEq, Eq)]
enum GoEmbed<'a> {
    /// `O` or `*O`, of the struct's package.
    Own(&'a str),
    /// `sync.Mutex` or `sync.RWMutex`.
    Lock,
    Unknown,
}

/// A struct declared at the top level and not generic.
#[derive(Debug, Default)]
struct GoStruct<'a> {
    /// The names of all fields, embedded ones too.
    members: BTreeSet<&'a str>,
    embeds: Vec<GoEmbed<'a>>,
    /// The other fields declared `T` or `*T`, with `T`.
    named: Vec<(&'a str, &'a str)>,
}

/// What a top-level declaration of a type declares.
#[derive(Debug)]
enum GoTypeDecl<'a> {
    Struct(GoStruct<'a>),
    /// `type A = B`.
    Alias,
    Other,
}

/// What a plain name means where a function selects from it.
#[derive(Debug, Clone, Copy)]
enum GoOperand<'a> {
    /// A parameter, the receiver or a local, declared with this type.
    Typed(GoParamType<'a>),
    /// Not bound in the function: a package variable, if there is one.
    Free(&'a str),
}

/// A use `v.member` in a function, where `v` has a written type.
#[derive(Debug)]
struct GoPromotedUse<'a> {
    file: usize,
    /// The package of `file`.
    own: GoPackage<'a>,
    /// The file that declares `v`, if it is a package variable.
    var_file: Option<usize>,
    /// The type of `v`.
    ty: GoType<'a>,
    member: &'a str,
}

/// What one version of the merge's Go files says about promoted names. Files
/// are indices.
#[derive(Debug, Default)]
struct GoPromotions<'a> {
    /// Every top-level declaration of a type.
    types: BTreeMap<GoType<'a>, Vec<(usize, GoTypeDecl<'a>)>>,
    /// Every method: its file, its package, the type of its receiver (`None`
    /// if not readable) and its name.
    methods: Vec<(usize, GoPackage<'a>, Option<&'a str>, &'a str)>,
    uses: Vec<GoPromotedUse<'a>>,
}

impl<'a> GoPromotions<'a> {
    /// Version `v` of `files`, with the uses on the structs in `lost`; `None`
    /// if a file can't be read.
    fn collect(files: &[&FileAnalysis<'a>], v: usize, lost: &[GoUnembedded<'a>]) -> Option<Self> {
        let mut out = Self::default();
        let mut packages: BTreeSet<GoPackage> = BTreeSet::new();
        // By file: its package, its imports and whether one is a dot import.
        let mut read: BTreeMap<usize, (GoPackage, Vec<GoImport>, bool)> = BTreeMap::new();
        // Package variables; `None`: no written type, or declared twice.
        let mut vars: HashMap<(GoPackage, &str), Option<(usize, GoParamType)>> = HashMap::new();
        // Resolved once every file is read.
        let mut uses: Vec<(usize, GoOperand, &str)> = Vec::new();
        for (i, f) in files.iter().enumerate() {
            let (path, src) = (f.path?, f.src[v]);
            let tree = f.tree(v)?;
            let decls = go_children(tree.root_node());
            let Some(name) = decls
                .iter()
                .find(|n| n.kind() == "package_clause")
                .and_then(|&n| text(go_inner(n)?, src))
            else {
                continue; // No such file in this version.
            };
            let package = (go_dir(path), name);
            if !name.ends_with("_test") {
                packages.insert(package); // Nothing can import the others.
            }
            let imports = go_imports(&decls, src);
            let has_sync = imports.contains(&(None, "sync"));
            for decl in decls {
                match decl.kind() {
                    "type_declaration" => {
                        for spec in go_children(decl) {
                            let name = spec.child_by_field_name("name");
                            if let Some(name) = name.and_then(|n| text(n, src)) {
                                let declared = go_type_decl(spec, has_sync, src);
                                out.types
                                    .entry((package, name))
                                    .or_default()
                                    .push((i, declared));
                            }
                        }
                    }
                    "var_declaration" => {
                        for spec in go_var_specs(decl) {
                            let ty = spec.child_by_field_name("type");
                            let ty = ty.and_then(|t| go_param_type(t, src)).map(|t| (i, t));
                            let mut c = spec.walk();
                            for name in spec.children_by_field_name("name", &mut c) {
                                let Some(name) = text(name, src) else {
                                    continue;
                                };
                                vars.entry((package, name))
                                    .and_modify(|known| *known = None)
                                    .or_insert(ty);
                            }
                        }
                    }
                    "function_declaration" | "method_declaration" => {
                        if let Some(receiver) = decl.child_by_field_name("receiver") {
                            let ty = go_children(receiver)
                                .first()
                                .and_then(|p| p.child_by_field_name("type"))
                                .and_then(|t| go_param_type(t, src))
                                .map(|(_, name)| name);
                            let name = decl.child_by_field_name("name");
                            let name = name.and_then(|n| text(n, src))?;
                            out.methods.push((i, package, ty, name));
                        }
                        let found = go_selections(decl, src);
                        uses.extend(found.into_iter().map(|(v, member)| (i, v, member)));
                    }
                    _ => {}
                }
            }
            let dot = imports.iter().any(|(alias, _)| *alias == Some("."));
            read.insert(i, (package, imports, dot));
        }
        for (file, operand, member) in uses {
            let Some(&(own, ..)) = read.get(&file) else {
                continue;
            };
            let (var_file, (qualifier, name)) = match operand {
                GoOperand::Typed(ty) => (None, ty),
                GoOperand::Free(v) => match vars.get(&(own, v)) {
                    Some(Some((declared, ty))) => (Some(*declared), *ty),
                    _ => continue,
                },
            };
            // The type is written in the variable's file.
            let Some((_, imports, dot)) = read.get(&var_file.unwrap_or(file)) else {
                continue;
            };
            let package = match qualifier {
                // A dot import may bring in any type name.
                None => (!dot).then_some(own),
                Some(q) => go_import_target(&packages, imports, q),
            };
            let Some(ty) = package.map(|p| (p, name)) else {
                continue;
            };
            if lost.iter().any(|l| l.outer == ty) {
                out.uses.push(GoPromotedUse {
                    file,
                    own,
                    var_file,
                    ty,
                    member,
                });
            }
        }
        Some(out)
    }

    /// The only declaration of `ty`, if it is a plain struct, and its file.
    fn structure(&self, ty: &GoType<'a>) -> Option<(usize, &GoStruct<'a>)> {
        match self.types.get(ty)?.as_slice() {
            [(file, GoTypeDecl::Struct(s))] => Some((*file, s)),
            _ => None,
        }
    }

    /// The files that declare the method `name` on the struct `ty`.
    fn method_files<'s>(
        &'s self,
        ty: GoType<'a>,
        name: &'s str,
    ) -> impl Iterator<Item = usize> + 's {
        self.methods
            .iter()
            .filter(move |(_, package, receiver, method)| {
                *package == ty.0 && *receiver == Some(ty.1) && *method == name
            })
            .map(|(file, ..)| *file)
    }

    /// Whether the struct `ty` itself declares the field or method `name`.
    fn declares(&self, ty: GoType<'a>, name: &str) -> bool {
        self.structure(&ty)
            .is_some_and(|(_, s)| s.members.contains(name))
            || self.method_files(ty, name).next().is_some()
    }

    /// Whether the struct `ty` may have a field or method `name` of its own:
    /// also through a receiver that can't be read, or that may be an alias.
    fn may_declare(&self, ty: GoType<'a>, name: &str) -> bool {
        let unclear = |receiver: Option<&'a str>| {
            let Some(receiver) = receiver else {
                return true;
            };
            let decls = self.types.get(&(ty.0, receiver)).map(Vec::as_slice);
            !matches!(
                decls,
                Some([(_, GoTypeDecl::Struct(_) | GoTypeDecl::Other)])
            )
        };
        self.declares(ty, name)
            || self.methods.iter().any(|(_, package, receiver, method)| {
                *package == ty.0 && *method == name && unclear(*receiver)
            })
    }

    /// The files of what the struct `outer` embeds besides `embedded`, if all
    /// of it is known to lack `name`.
    fn other_embeds(&self, outer: GoType<'a>, embedded: &str, name: &str) -> Option<Vec<usize>> {
        let mut files = Vec::new();
        for embed in &self.structure(&outer)?.1.embeds {
            match embed {
                GoEmbed::Own(o) if *o == embedded => {}
                GoEmbed::Own(o) => {
                    let ty = (outer.0, *o);
                    let (file, s) = self.structure(&ty)?;
                    if !s.embeds.is_empty() || self.may_declare(ty, name) {
                        return None;
                    }
                    files.push(file);
                }
                GoEmbed::Lock if !GO_LOCKS.contains(&name) => {}
                GoEmbed::Lock | GoEmbed::Unknown => return None,
            }
        }
        Some(files)
    }
}

/// Report uses of a name that a Go struct only had from an embedded struct,
/// which the other side turned into a named field or removed (see the module
/// docs). `None`: nothing to report.
fn go_lost_promotions<'a>(
    scanned: &[(&FileAnalysis<'a>, Family, [Collected<'a>; 3])],
    out: &mut Vec<Finding>,
) -> Option<()> {
    let go = || {
        scanned
            .iter()
            .filter(|(_, fam, _)| *fam == Family::Go)
            .filter_map(|(f, _, row)| Some((f.path?, *f, row)))
    };
    let mut lost = go_unembedded(go().map(|(path, _, row)| (path, row)));
    if lost.is_empty() {
        return None;
    }
    let files: Vec<&FileAnalysis> = go().map(|(_, f, _)| f).collect();
    // A file that can't be read may declare anything.
    if !files.iter().all(|f| (0..4).all(|v| f.tree_ok(v))) {
        return None;
    }
    let merged = GoPromotions::collect(&files, MERGED, &lost)?;
    lost.retain(|l| merged.uses.iter().any(|u| u.ty == l.outer));
    if lost.is_empty() {
        return None;
    }
    let base = GoPromotions::collect(&files, BASE, &lost)?;
    let ours = GoPromotions::collect(&files, OURS, &lost)?;
    let theirs = GoPromotions::collect(&files, THEIRS, &lost)?;
    for l in &lost {
        let (remover, user) = match l.side {
            MergeSide::Ours => (&ours, &theirs),
            MergeSide::Theirs => (&theirs, &ours),
        };
        go_lost_promotion(&files, l, [&base, remover, user, &merged], out);
    }
    Some(())
}

/// Report the uses that lost `lost.embedded`, one finding for each file.
/// `versions`: base, the side that changed the struct, the other side and
/// the merged result. `None`: unknown, nothing more to report.
fn go_lost_promotion<'a>(
    files: &[&FileAnalysis<'a>],
    lost: &GoUnembedded<'a>,
    versions: [&GoPromotions<'a>; 4],
    out: &mut Vec<Finding>,
) -> Option<()> {
    let [base, remover, user, merged] = versions;
    let outer = lost.outer;
    let embedded: GoType = (outer.0, lost.embedded);
    // The files that declare either struct in any version.
    let mut declaring = BTreeSet::new();
    for (v, embeds) in versions.into_iter().zip([true, false, true, false]) {
        let (file, k) = v.structure(&outer)?;
        if k.embeds.contains(&GoEmbed::Own(lost.embedded)) != embeds {
            return None;
        }
        declaring.extend([file, v.structure(&embedded)?.0]);
    }
    // A remover that still uses such a name has it from somewhere unseen.
    if remover
        .uses
        .iter()
        .any(|u| u.ty == outer && versions.iter().any(|v| v.declares(embedded, u.member)))
    {
        return None;
    }
    let constrained = |i: usize| files.get(i).map_or(true, |f| go_constrained(f));
    if declaring.iter().any(|&i| constrained(i)) {
        return None;
    }
    let in_test = |i: usize| {
        let path = files.get(i).and_then(|f| f.path);
        path.map_or(true, |p| p.ends_with("_test.go"))
    };
    // Whether `u` compiles in version `v` thanks to the embedded struct alone,
    // or would if the struct were still embedded.
    let promoted = |v: &GoPromotions<'a>, u: &GoPromotedUse<'a>| -> Option<bool> {
        let local = u.own == outer.0;
        if !v.declares(embedded, u.member)
            || !(local || go_exported(outer.1) && go_exported(u.member))
        {
            return None;
        }
        let mut needs = v.other_embeds(outer, lost.embedded, u.member)?;
        needs.extend(v.method_files(embedded, u.member));
        // Only the tests of a package see what its test files declare.
        let test = in_test(u.file);
        let mut declared = declaring.iter().chain(&needs);
        let visible = declared.all(|&i| !in_test(i) || test && local)
            && u.var_file.map_or(true, |i| !in_test(i) || test);
        needs.extend(u.var_file);
        Some(visible && !needs.into_iter().any(constrained))
    };
    let name = outer.1;
    // By file, the lost names used in it.
    let mut broken: BTreeMap<usize, BTreeSet<&str>> = BTreeMap::new();
    for u in merged.uses.iter().filter(|u| u.ty == outer) {
        let known = broken.get(&u.file).is_some_and(|b| b.contains(u.member));
        if known
            || versions.iter().any(|v| v.may_declare(outer, u.member))
            || promoted(merged, u) != Some(true)
        {
            continue;
        }
        let kept = user.uses.iter().any(|w| {
            (w.file, w.ty, w.member) == (u.file, u.ty, u.member) && promoted(user, w) == Some(true)
        });
        if kept {
            broken.entry(u.file).or_default().insert(u.member);
        }
    }
    broken.retain(|&i, _| !constrained(i));
    // The field that took the place of the embedded one.
    let old = &base.structure(&outer)?.1.members;
    let new = remover.structure(&outer)?.1.named.iter();
    let field = new
        .filter(|(n, ty)| *ty == lost.embedded && !old.contains(n))
        .map(|(n, _)| *n)
        .next();
    let (o, side, other) = (lost.embedded, lost.side.name(), lost.side.other().name());
    let did = match field {
        Some(p) => format!("{side} turned the embedded `{o}` of `{name}` into the field `{p}`"),
        None => format!("{side} removed the embedded `{o}` of `{name}`"),
    };
    for (i, names) in broken {
        let list: Vec<String> = names.iter().map(|n| format!("`{n}`")).collect();
        out.push(Finding {
            path: files.get(i)?.path.map(str::to_string),
            kind: FindingKind::BrokenReference,
            symbol: format!("{name}.{}", names.first()?),
            side: Some(lost.side),
            message: format!(
                "{did}, but {other} uses {} on it, which the merge kept",
                list.join(", ")
            ),
        });
    }
    Some(())
}

/// What the `type_spec` or `type_alias` at `spec`, at the top level, declares.
/// `has_sync`: the file imports `sync` under its own name.
fn go_type_decl<'a>(spec: Node, has_sync: bool, src: &'a str) -> GoTypeDecl<'a> {
    if spec.kind() != "type_spec" {
        return GoTypeDecl::Alias;
    }
    let generic = spec.child_by_field_name("type_parameters").is_some();
    let ty = spec.child_by_field_name("type");
    let Some(ty) = ty.filter(|t| t.kind() == "struct_type" && !generic) else {
        return GoTypeDecl::Other;
    };
    let mut out = GoStruct::default();
    for list in go_children(ty) {
        for member in go_struct_members(list, src) {
            let Some(name) = member.name else {
                return GoTypeDecl::Other;
            };
            out.members.insert(name);
            let ty = go_field_type(&member, src);
            if member.embedded {
                out.embeds.push(match ty {
                    Some((None, o)) => GoEmbed::Own(o),
                    Some((Some("sync"), "Mutex" | "RWMutex")) if has_sync => GoEmbed::Lock,
                    _ => GoEmbed::Unknown,
                });
            } else if let Some((None, ty)) = ty {
                out.named.push((name, ty));
            }
        }
    }
    GoTypeDecl::Struct(out)
}

/// The `var_spec`s of a `var_declaration`, also those in parentheses.
fn go_var_specs(decl: Node) -> Vec<Node> {
    go_children(decl)
        .into_iter()
        .flat_map(|n| match n.kind() {
            "var_spec_list" => go_children(n),
            _ => vec![n],
        })
        .filter(|n| n.kind() == "var_spec")
        .collect()
}

/// The selectors `v.member` in a top-level function, where it is clear which
/// `v` is meant: a parameter, the receiver or a local with a written type
/// whose name the function binds once, or a name it does not bind.
fn go_selections<'a>(function: Node, src: &'a str) -> Vec<(GoOperand<'a>, &'a str)> {
    if go_generic(function, src) {
        return Vec::new();
    }
    let params = go_param_types(function, src);
    // Locals with a written type, and where each one is known.
    let mut locals: HashMap<&str, (GoParamType, Range<usize>)> = HashMap::new();
    let mut found = Vec::new();
    let bound = go_bound(function, src, |node| match node.kind() {
        "var_declaration" => {
            let Some(end) = node.parent().map(|block| block.end_byte()) else {
                return;
            };
            for spec in go_var_specs(node) {
                let ty = spec.child_by_field_name("type");
                let Some(ty) = ty.and_then(|t| go_param_type(t, src)) else {
                    continue;
                };
                let mut c = spec.walk();
                for name in spec.children_by_field_name("name", &mut c) {
                    let known = spec.end_byte()..end;
                    locals.extend(text(name, src).map(|n| (n, (ty, known))));
                }
            }
        }
        "selector_expression" => {
            let field = |name| node.child_by_field_name(name);
            let operand = field("operand").filter(|o| o.kind() == "identifier");
            let names = operand.and_then(|o| Some((text(o, src)?, text(field("field")?, src)?)));
            found.extend(names.map(|(v, member)| (node.start_byte(), v, member)));
        }
        _ => {}
    });
    found
        .into_iter()
        .filter_map(|(at, v, member)| {
            let operand = match bound.get(v) {
                None => GoOperand::Free(v),
                Some(1) => GoOperand::Typed(match (params.get(v), locals.get(v)) {
                    (Some(ty), _) => *ty,
                    // A local type or variable may hide the type's name.
                    (None, Some((ty, known)))
                        if known.contains(&at) && !bound.contains_key(ty.0.unwrap_or(ty.1)) =>
                    {
                        *ty
                    }
                    _ => return None,
                }),
                Some(_) => return None,
            };
            Some((operand, member))
        })
        .collect()
}

// ------------------------------------------------------------ TypeScript

fn ts_node<'a>(node: Node, src: &'a str, out: &mut Collected<'a>) {
    match node.kind() {
        "interface_declaration" => {
            let Some(name) = node.child_by_field_name("name").and_then(|n| text(n, src)) else {
                return;
            };
            let mut c = node.walk();
            let extends = node
                .children(&mut c)
                .any(|ch| matches!(ch.kind(), "extends_type_clause" | "extends_clause"));
            let shape = match node.child_by_field_name("body") {
                Some(body) if !extends => ts_members(body, src),
                _ => Shape::Unknown,
            };
            declare(&mut out.shapes, (String::new(), name), shape);
        }
        "class_declaration" | "abstract_class_declaration" => {
            let Some(name) = node.child_by_field_name("name").and_then(|n| text(n, src)) else {
                return;
            };
            let shape = match node.child_by_field_name("body") {
                Some(body) => ts_class_shape(node, body, src),
                None => Shape::Unknown,
            };
            declare(&mut out.shapes, (String::new(), name), shape);
        }
        "type_alias_declaration" => {
            let (Some(name), Some(value)) = (
                node.child_by_field_name("name").and_then(|n| text(n, src)),
                node.child_by_field_name("value"),
            ) else {
                return;
            };
            let shape = if value.kind() == "object_type" {
                ts_members(value, src)
            } else {
                Shape::Unknown
            };
            declare(&mut out.shapes, (String::new(), name), shape);
        }
        "variable_declarator" => {
            let Some(value) = node.child_by_field_name("value") else {
                return;
            };
            if matches!(
                value.kind(),
                "arrow_function" | "function_expression" | "function"
            ) {
                if let Some(name) = node.child_by_field_name("name").and_then(|n| text(n, src)) {
                    ts_params(name, value, src, out);
                }
            }
            let Some(ty) = node.child_by_field_name("type") else {
                return;
            };
            if let Some(ty) = ty.named_child(0).and_then(|t| ts_ty(t, src)) {
                ts_value(ty, value, src, out);
            }
        }
        "satisfies_expression" => {
            let (Some(value), Some(ty)) = (node.named_child(0), node.named_child(1)) else {
                return;
            };
            if let Some(ty) = ts_ty(ty, src) {
                ts_value(ty, value, src, out);
            }
        }
        "function_declaration" | "function_signature" => {
            if let Some(name) = node.child_by_field_name("name").and_then(|n| text(n, src)) {
                ts_params(name, node, src, out);
            }
        }
        "return_statement" => {
            let Some(value) = node.named_child(0) else {
                return;
            };
            let mut f = node.parent();
            while let Some(n) = f {
                if FUNCTIONS.contains(&n.kind()) {
                    break;
                }
                f = n.parent();
            }
            if let Some(ty) = f.and_then(|f| ts_return_ty(f, src)) {
                ts_value(ty, value, src, out);
            }
        }
        "arrow_function" => {
            let Some(body) = node.child_by_field_name("body") else {
                return;
            };
            if body.kind() == "statement_block" {
                return; // Its `return`s are read on their own.
            }
            if let Some(ty) = ts_return_ty(node, src) {
                ts_value(ty, body, src, out);
            }
        }
        "call_expression" => ts_call(node, src, out),
        "import_statement" => ts_import(node, src, out),
        "export_statement" => ts_export(node, src, out),
        _ => {}
    }
}

/// The names an `import` binds. A named import of a relative module
/// (`import { f, g as h } from './m'`) records where each comes from; any
/// other binding (default, namespace, a package) records `None`, so a call
/// through it is never typed.
fn ts_import<'a>(node: Node, src: &'a str, out: &mut Collected<'a>) {
    let spec = node
        .child_by_field_name("source")
        .and_then(|s| ts_key(s, src))
        .filter(|s| s.starts_with("./") || s.starts_with("../"));
    let mut c = node.walk();
    for clause in node.named_children(&mut c) {
        if clause.kind() != "import_clause" {
            continue;
        }
        let mut c = clause.walk();
        for child in clause.named_children(&mut c) {
            match child.kind() {
                "named_imports" => {
                    let mut c = child.walk();
                    for s in child.named_children(&mut c) {
                        if s.kind() != "import_specifier" {
                            continue;
                        }
                        let name = s.child_by_field_name("name").and_then(|n| text(n, src));
                        let local = s
                            .child_by_field_name("alias")
                            .and_then(|n| text(n, src))
                            .or(name);
                        let Some(local) = local else { continue };
                        match (spec, name) {
                            (Some(spec), Some(name)) => bind(&mut out.imports, local, (spec, name)),
                            _ => {
                                out.imports.insert(local, None);
                            }
                        }
                    }
                }
                "identifier" | "namespace_import" => {
                    let id = if child.kind() == "identifier" {
                        Some(child)
                    } else {
                        let mut c = child.walk();
                        let id = child
                            .named_children(&mut c)
                            .find(|n| n.kind() == "identifier");
                        id
                    };
                    if let Some(local) = id.and_then(|n| text(n, src)) {
                        out.imports.insert(local, None);
                    }
                }
                _ => {}
            }
        }
    }
}

/// The names an `export` exports from this file: a declared function or
/// variable (`export function f`, `export const f = ..`) or an export list
/// (`export { f, g as h }`). Re-exports (`.. from './m'`) and default
/// exports are skipped.
fn ts_export<'a>(node: Node, src: &'a str, out: &mut Collected<'a>) {
    if node.child_by_field_name("source").is_some() {
        return;
    }
    let mut c = node.walk();
    if node.children(&mut c).any(|ch| ch.kind() == "default") {
        return;
    }
    if let Some(decl) = node.child_by_field_name("declaration") {
        let decl = if decl.kind() == "ambient_declaration" {
            match decl.named_child(0) {
                Some(d) => d,
                None => return,
            }
        } else {
            decl
        };
        match decl.kind() {
            "function_declaration" | "function_signature" => {
                if let Some(name) = decl.child_by_field_name("name").and_then(|n| text(n, src)) {
                    bind(&mut out.exports, name, name);
                }
            }
            "lexical_declaration" | "variable_declaration" => {
                let mut c = decl.walk();
                for d in decl.named_children(&mut c) {
                    if d.kind() != "variable_declarator" {
                        continue;
                    }
                    let name = d.child_by_field_name("name");
                    if let Some(name) = name.filter(|n| n.kind() == "identifier") {
                        if let Some(name) = text(name, src) {
                            bind(&mut out.exports, name, name);
                        }
                    }
                }
            }
            _ => {}
        }
        return;
    }
    let mut c = node.walk();
    for clause in node.named_children(&mut c) {
        if clause.kind() != "export_clause" {
            continue;
        }
        let mut c = clause.walk();
        for s in clause.named_children(&mut c) {
            if s.kind() != "export_specifier" {
                continue;
            }
            let name = s.child_by_field_name("name").and_then(|n| text(n, src));
            let exported = s
                .child_by_field_name("alias")
                .and_then(|n| ts_key(n, src).or_else(|| text(n, src)))
                .or(name);
            if let (Some(name), Some(exported)) = (name, exported) {
                bind(&mut out.exports, exported, name);
            }
        }
    }
}

/// Where a relative module specifier imported from file `from` points
/// among the TypeScript files of the merge (`index` maps their paths to
/// positions), in TypeScript's lookup order: the path as written, `.js`
/// written for `.ts`, an added extension, then `index` in a directory.
fn ts_module(from: &str, spec: &str, index: &HashMap<&str, usize>) -> Option<usize> {
    let dir = from.rfind('/').map_or("", |i| &from[..i]);
    let joined = if dir.is_empty() {
        spec.to_string()
    } else {
        format!("{dir}/{spec}")
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in joined.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            p => parts.push(p),
        }
    }
    let base = parts.join("/");
    let mut candidates = vec![base.clone()];
    for (js, ts) in [
        (".js", ".ts"),
        (".js", ".tsx"),
        (".jsx", ".tsx"),
        (".mjs", ".mts"),
        (".cjs", ".cts"),
    ] {
        if let Some(stem) = base.strip_suffix(js) {
            candidates.push(format!("{stem}{ts}"));
        }
    }
    for ext in ["ts", "tsx", "mts", "cts", "d.ts"] {
        candidates.push(format!("{base}.{ext}"));
    }
    for ext in ["ts", "tsx", "d.ts"] {
        candidates.push(format!("{base}/index.{ext}"));
    }
    candidates
        .iter()
        .find_map(|c| index.get(c.as_str()).copied())
}

/// Type the literals each TypeScript file passes to functions it imports
/// from another file of the merge, by that file's declared parameter
/// types; the rest are dropped. `cs` holds one version of every file,
/// `paths` their paths (`None` for a file that is not TypeScript or has
/// no path).
fn ts_link_imports<'a>(paths: &[Option<&str>], mut cs: Vec<&mut Collected<'a>>) {
    if cs.iter().all(|c| c.pending.is_empty()) {
        return;
    }
    let index: HashMap<&str, usize> = paths
        .iter()
        .enumerate()
        .filter_map(|(i, p)| Some(((*p)?, i)))
        .collect();
    let typed: Vec<Vec<Option<&'a str>>> = cs
        .iter()
        .zip(paths)
        .map(|(c, from)| {
            c.pending
                .iter()
                .map(|a| {
                    let (spec, name) = (*c.imports.get(a.callee)?)?;
                    let target = &cs[ts_module((*from)?, spec, &index)?];
                    let local = (*target.exports.get(name)?)?;
                    let types = target.params.get(local)?.as_ref()?;
                    arg_type(types, a)
                })
                .collect()
        })
        .collect();
    for (c, names) in cs.iter_mut().zip(typed) {
        for (a, name) in std::mem::take(&mut c.pending).into_iter().zip(names) {
            if let Some(name) = name {
                c.literals.push(Literal { name, ..a.literal });
            }
        }
    }
}

/// The nodes a `return` returns from.
const FUNCTIONS: &[&str] = &[
    "function_declaration",
    "function_expression",
    "function",
    "arrow_function",
    "method_definition",
    "generator_function_declaration",
    "generator_function",
];

/// `Name`, `Name[]` or `Array<Name>` (`ReadonlyArray` too).
fn ts_ty<'a>(ty: Node, src: &'a str) -> Option<Ty<'a>> {
    match ty.kind() {
        "array_type" => ts_type_name(ty.named_child(0)?, src).map(Ty::Many),
        "generic_type"
            if matches!(
                text(ty.child_by_field_name("name")?, src)?,
                "Array" | "ReadonlyArray"
            ) =>
        {
            let args = ty.child_by_field_name("type_arguments")?;
            if args.named_child_count() != 1 {
                return None;
            }
            ts_type_name(args.named_child(0)?, src).map(Ty::Many)
        }
        _ => ts_type_name(ty, src).map(Ty::One),
    }
}

/// The type function `f` declares it returns; for an async function,
/// `T` of a declared `Promise<T>`. Generators return no plain value.
fn ts_return_ty<'a>(f: Node, src: &'a str) -> Option<Ty<'a>> {
    if f.kind().contains("generator") {
        return None;
    }
    let mut c = f.walk();
    let (mut is_async, mut star) = (false, false);
    for ch in f.children(&mut c) {
        match ch.kind() {
            "async" => is_async = true,
            "*" => star = true,
            _ => {}
        }
    }
    if star {
        return None;
    }
    let ty = f.child_by_field_name("return_type")?.named_child(0)?;
    if is_async {
        if ty.kind() != "generic_type" || text(ty.child_by_field_name("name")?, src)? != "Promise" {
            return None;
        }
        let args = ty.child_by_field_name("type_arguments")?;
        if args.named_child_count() != 1 {
            return None;
        }
        return ts_ty(args.named_child(0)?, src);
    }
    ts_ty(ty, src)
}

/// `value` (parentheses unwrapped) checked against `ty`: an object literal,
/// or for an array type each object of an array literal.
fn ts_value<'a>(ty: Ty<'a>, value: Node, src: &'a str, out: &mut Collected<'a>) {
    let value = unparen(value);
    match ty {
        Ty::One(name) => ts_literal(name, value, src, out),
        Ty::Many(name) if value.kind() == "array" => {
            let mut c = value.walk();
            for el in value.named_children(&mut c) {
                ts_literal(name, unparen(el), src, out);
            }
        }
        Ty::Many(_) => {}
    }
}

fn unparen(mut n: Node) -> Node {
    while n.kind() == "parenthesized_expression" {
        match n.named_child(0) {
            Some(inner) => n = inner,
            None => break,
        }
    }
    n
}

/// Record the parameter types of function `name` (`f`, its declaration or
/// the arrow or function expression bound to it).
fn ts_params<'a>(name: &'a str, f: Node, src: &'a str, out: &mut Collected<'a>) {
    let Some(params) = f.child_by_field_name("parameters") else {
        return;
    };
    let mut types = Vec::new();
    let mut c = params.walk();
    for p in params.named_children(&mut c) {
        match p.kind() {
            "required_parameter" | "optional_parameter" => {
                let pattern = p.child_by_field_name("pattern");
                if pattern.is_some_and(|n| n.kind() == "rest_pattern") {
                    break; // Later positions all go to the rest.
                }
                if pattern.and_then(|n| text(n, src)) == Some("this") {
                    continue; // `this: T` takes no argument.
                }
                let ty = p
                    .child_by_field_name("type")
                    .and_then(|t| t.named_child(0))
                    .and_then(|t| ts_ty(t, src));
                types.push(ty);
            }
            "comment" => {}
            _ => break,
        }
    }
    out.params
        .entry(name)
        .and_modify(|known| {
            if known.as_ref() != Some(&types) {
                *known = None;
            }
        })
        .or_insert(Some(types));
}

/// Object literals passed to a function called by its plain name.
fn ts_call<'a>(node: Node, src: &'a str, out: &mut Collected<'a>) {
    let (Some(callee), Some(args)) = (
        node.child_by_field_name("function"),
        node.child_by_field_name("arguments"),
    ) else {
        return;
    };
    if callee.kind() != "identifier" || args.kind() != "arguments" {
        return; // A method, or a tagged template.
    }
    let Some(callee) = text(callee, src) else {
        return;
    };
    let mut c = args.walk();
    let mut index = 0;
    for arg in args.named_children(&mut c) {
        let arg = unparen(arg);
        match arg.kind() {
            "comment" => continue,
            "spread_element" => return, // Later positions are unknown.
            "object" => {
                if let Some(literal) = ts_object("", arg, src) {
                    out.args.push(Arg {
                        callee,
                        index,
                        in_array: false,
                        literal,
                    });
                }
            }
            "array" => {
                let mut c = arg.walk();
                for el in arg.named_children(&mut c) {
                    if let Some(literal) = ts_object("", unparen(el), src) {
                        out.args.push(Arg {
                            callee,
                            index,
                            in_array: true,
                            literal,
                        });
                    }
                }
            }
            _ => {}
        }
        index += 1;
    }
}

/// Type the literals passed as arguments, now that every function of the
/// file is known. Those passed to a function the file imports by name wait
/// in `pending` for the other files of the merge; the rest are dropped.
fn ts_resolve_args(out: &mut Collected) {
    for a in std::mem::take(&mut out.args) {
        let Some(known) = out.params.get(a.callee) else {
            if matches!(out.imports.get(a.callee), Some(Some(_))) {
                out.pending.push(a);
            }
            continue;
        };
        let Some(name) = known.as_ref().and_then(|types| arg_type(types, &a)) else {
            continue;
        };
        out.literals.push(Literal { name, ..a.literal });
    }
}

/// The type name `a`'s literal is checked against, given the callee's
/// declared parameter types.
fn arg_type<'a>(types: &[Option<Ty<'a>>], a: &Arg) -> Option<&'a str> {
    match (types.get(a.index), a.in_array) {
        (Some(Some(Ty::One(n))), false) | (Some(Some(Ty::Many(n))), true) => Some(*n),
        _ => None,
    }
}

fn ts_type_name<'a>(ty: Node, src: &'a str) -> Option<&'a str> {
    match ty.kind() {
        "type_identifier" => text(ty, src),
        "nested_type_identifier" => text(ty.child_by_field_name("name")?, src),
        "generic_type" => ts_type_name(ty.child_by_field_name("name")?, src),
        _ => None,
    }
}

/// A property name: identifiers as written, string keys unquoted.
fn ts_key<'a>(n: Node, src: &'a str) -> Option<&'a str> {
    match n.kind() {
        "property_identifier" | "private_property_identifier" | "number" => text(n, src),
        "string" => {
            let t = text(n, src)?;
            t.get(1..t.len().checked_sub(1)?)
        }
        _ => None,
    }
}

fn ts_members<'a>(body: Node, src: &'a str) -> Shape<'a> {
    ts_shape(ts_object_members(body, src))
}

/// Accumulate a shape in declaration order. Any member whose key cannot be
/// read (an index, call or construct signature, or a computed key) makes the
/// whole shape unknown rather than silently leaving part of it out.
fn ts_shape<'t, 'a>(members: impl IntoIterator<Item = TsMember<'t, 'a>>) -> Shape<'a> {
    let mut fields = Vec::new();
    let mut required = BTreeSet::new();
    for m in members {
        let Some(key) = m.name else {
            return Shape::Unknown;
        };
        fields.push(key);
        if m.required {
            required.insert(key);
        }
    }
    known(fields, required)
}

/// The structural instance shape of a class. Static members do not belong to
/// it. The shared field reader drops methods and constructor parameter
/// properties, so inspect the body too: an ordinary constructor adds no
/// structural field, but other unsupported instance members make the shape
/// unknown. This keeps an unreadable class from looking like a fields-only
/// class with a smaller set of required properties.
fn ts_class_shape<'a>(class: Node, body: Node, src: &'a str) -> Shape<'a> {
    let mut c = class.walk();
    let inherited = class
        .children(&mut c)
        .filter(|n| n.kind() == "class_heritage")
        .any(|h| {
            let mut c = h.walk();
            let extends = h
                .named_children(&mut c)
                .any(|n| n.kind() == "extends_clause");
            extends
        });
    if inherited {
        return Shape::Unknown;
    }

    let mut c = body.walk();
    for m in body.named_children(&mut c) {
        if m.kind() == "comment" || m.kind() == "class_static_block" || ts_static(m) {
            continue;
        }
        match m.kind() {
            "public_field_definition" | "field_definition" => {
                if !ts_public_field(m, src) {
                    return Shape::Unknown;
                }
            }
            "method_definition" | "method_signature" | "abstract_method_signature" => {
                let constructor =
                    m.child_by_field_name("name").and_then(|n| text(n, src)) == Some("constructor");
                if !constructor {
                    return Shape::Unknown;
                }
                let Some(params) = m.child_by_field_name("parameters") else {
                    return Shape::Unknown;
                };
                let mut c = params.walk();
                let parameter_property = params.named_children(&mut c).any(|p| {
                    let mut c = p.walk();
                    let property = p
                        .children(&mut c)
                        .any(|ch| matches!(ch.kind(), "accessibility_modifier" | "readonly"));
                    property
                });
                if parameter_property {
                    return Shape::Unknown;
                }
            }
            // Index signatures, decorators and future member kinds are not a
            // complete, readable instance shape.
            _ => return Shape::Unknown,
        }
    }

    let members = ts_class_fields(body, src)
        .into_iter()
        .filter(|m| !ts_static(m.node))
        .map(|mut m| {
            // `ts_class_fields` marks initialized fields optional for heads-up
            // reports. An annotated object literal gets no such default: every
            // public instance field without `?`, including `x = 1` and `x!: T`,
            // is required here. Leave the shared reader's flags unchanged.
            let mut c = m.node.walk();
            m.required = !m.node.children(&mut c).any(|ch| ch.kind() == "?");
            m
        });
    ts_shape(members)
}

fn ts_static(member: Node) -> bool {
    let mut c = member.walk();
    let is_static = member.children(&mut c).any(|ch| ch.kind() == "static");
    is_static
}

/// Whether a field is public for structural object-literal checking. A
/// private/protected field also prevents structural assignment from a literal,
/// so its class shape cannot be compared like a fields-only interface.
fn ts_public_field(member: Node, src: &str) -> bool {
    let mut c = member.walk();
    for ch in member.children(&mut c) {
        if ch.kind() == "accessibility_modifier" {
            return text(ch, src) == Some("public");
        }
    }
    let name = member
        .child_by_field_name("name")
        .or_else(|| member.child_by_field_name("property"));
    !name.is_some_and(|n| n.kind() == "private_property_identifier")
}

/// One member of a TypeScript interface body or object type, as
/// [`ts_object_members`] reads it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TsMember<'t, 's> {
    pub(crate) node: Node<'t>,
    /// The key of a property or method signature (string keys unquoted);
    /// `None` for an index, call or construct signature or a computed key.
    pub(crate) name: Option<&'s str>,
    /// Written without `?`: a literal of the type must set it.
    pub(crate) required: bool,
}

/// The members of an `interface_body` or `object_type`, comments dropped.
/// The shared reader of the fields check and the heads-up contracts
/// (`headsup::contract`).
pub(crate) fn ts_object_members<'t, 's>(body: Node<'t>, src: &'s str) -> Vec<TsMember<'t, 's>> {
    let mut out = Vec::new();
    let mut c = body.walk();
    for m in body.named_children(&mut c) {
        if m.kind() == "comment" {
            continue;
        }
        let name = match m.kind() {
            "property_signature" | "method_signature" => {
                m.child_by_field_name("name").and_then(|n| ts_key(n, src))
            }
            _ => None,
        };
        let mut c = m.walk();
        let optional = m.children(&mut c).any(|ch| ch.kind() == "?");
        out.push(TsMember {
            node: m,
            name,
            required: !optional,
        });
    }
    out
}

/// The field declarations of a TypeScript or JavaScript `class_body`
/// (`x: T`, `x?: T`, `x = 1`, `#x`), comments and methods dropped. A
/// field is named like a [`ts_object_members`] key (string keys
/// unquoted); `name` is `None` for a computed key. It is required when
/// written without `?` and without an initializer. The shared reader of
/// the heads-up contracts (`headsup::contract`), kept beside the
/// interface reader so both name a member alike.
pub(crate) fn ts_class_fields<'t, 's>(body: Node<'t>, src: &'s str) -> Vec<TsMember<'t, 's>> {
    let mut out = Vec::new();
    let mut c = body.walk();
    for m in body.named_children(&mut c) {
        if !matches!(m.kind(), "public_field_definition" | "field_definition") {
            continue;
        }
        let name = m
            .child_by_field_name("name")
            .or_else(|| m.child_by_field_name("property"))
            .and_then(|n| ts_key(n, src));
        let mut c = m.walk();
        let optional = m.children(&mut c).any(|ch| ch.kind() == "?");
        out.push(TsMember {
            node: m,
            name,
            required: !optional && m.child_by_field_name("value").is_none(),
        });
    }
    out
}

/// One class-level field of a Python class body, as [`py_class_fields`]
/// reads it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PyField<'t, 's> {
    /// The `assignment` (`x: int`, `x = 1`, `x: int = 1`).
    pub(crate) node: Node<'t>,
    pub(crate) name: &'s str,
    /// The annotation, if any (`int` in `x: int = 1`).
    pub(crate) annotation: Option<Node<'t>>,
    /// Annotated without a value: a dataclass (or `NamedTuple`,
    /// `TypedDict`) built from the class must set it.
    pub(crate) required: bool,
}

/// The class-level fields of a Python class `block`: each statement that
/// assigns or annotates one plain name (`x: int`, `x = 1`). Tuple and
/// attribute targets, methods and nested classes are skipped. The shared
/// reader of the heads-up contracts (`headsup::contract`).
pub(crate) fn py_class_fields<'t, 's>(body: Node<'t>, src: &'s str) -> Vec<PyField<'t, 's>> {
    let mut out = Vec::new();
    let mut c = body.walk();
    for s in body.named_children(&mut c) {
        if s.kind() != "expression_statement" {
            continue;
        }
        let Some(a) = s.named_child(0).filter(|a| a.kind() == "assignment") else {
            continue;
        };
        let Some(name) = a
            .child_by_field_name("left")
            .filter(|l| l.kind() == "identifier")
            .and_then(|l| text(l, src))
        else {
            continue;
        };
        let annotation = a.child_by_field_name("type");
        out.push(PyField {
            node: a,
            name,
            annotation,
            required: annotation.is_some() && a.child_by_field_name("right").is_none(),
        });
    }
    out
}

fn ts_literal<'a>(name: &'a str, value: Node, src: &'a str, out: &mut Collected<'a>) {
    if let Some(literal) = ts_object(name, value, src) {
        out.literals.push(literal);
    }
}

/// `value` as a literal of `name`, if it is an object literal.
fn ts_object<'a>(name: &'a str, value: Node, src: &'a str) -> Option<Literal<'a>> {
    if value.kind() != "object" {
        return None;
    }
    let mut keys = BTreeSet::new();
    let mut open = false;
    let mut c = value.walk();
    for p in value.named_children(&mut c) {
        let key = match p.kind() {
            "pair" | "method_definition" => p
                .child_by_field_name("key")
                .or_else(|| p.child_by_field_name("name")),
            "shorthand_property_identifier" => Some(p),
            "comment" => continue,
            _ => None, // Spread, accessor or anything else: can't judge.
        };
        let key = key.and_then(|k| match k.kind() {
            "shorthand_property_identifier" => text(k, src),
            _ => ts_key(k, src),
        });
        match key {
            Some(k) => {
                keys.insert(k);
            }
            None => open = true,
        }
    }
    Some(Literal {
        name,
        keys,
        positional: None,
        open,
        ..Literal::default()
    })
}

#[cfg(test)]
mod tests {
    use super::super::{check, check_merge, FileVersions};
    use super::*;

    fn rust() -> Language {
        Language::from_name("rust").expect("the rust pack is registered")
    }

    /// One merge of one file. The changing side edits the type (`old` to
    /// `new`), the other side adds `lit` after it; `merged` is `new` plus
    /// `lit` unless the case says otherwise. `expect`: the symbol a
    /// missing-field finding must name, `None` for no such finding.
    struct Case {
        name: &'static str,
        lang: Language,
        old: &'static str,
        new: &'static str,
        lit: &'static str,
        expect: Option<&'static str>,
    }

    fn missing(findings: &[Finding]) -> Vec<&Finding> {
        findings
            .iter()
            .filter(|f| f.kind == FindingKind::MissingField)
            .collect()
    }

    fn run(cases: &[Case]) {
        for c in cases {
            let head = if c.lang == Language::Go {
                "package p\n\n"
            } else {
                ""
            };
            let base = format!("{head}{}\n", c.old);
            let ours = format!("{head}{}\n", c.new);
            let theirs = format!("{head}{}\n\n{}\n", c.old, c.lit);
            let merged = format!("{head}{}\n\n{}\n", c.new, c.lit);
            // Both directions: the changing side is ours, then theirs.
            for (o, t, side) in [
                (&ours, &theirs, MergeSide::Ours),
                (&theirs, &ours, MergeSide::Theirs),
            ] {
                let findings = check(c.lang, &base, o, t, &merged);
                let found = missing(&findings);
                match c.expect {
                    Some(sym) => {
                        assert_eq!(found.len(), 1, "{} ({side:?}): {findings:#?}", c.name);
                        assert_eq!(found[0].symbol, sym, "{}", c.name);
                        assert_eq!(found[0].side, Some(side), "{}", c.name);
                    }
                    None => assert!(found.is_empty(), "{} ({side:?}): {findings:#?}", c.name),
                }
            }
        }
    }

    #[test]
    fn literal_written_for_the_old_fields_is_reported() {
        run(&[
            Case {
                name: "rust: added field, literal without it",
                lang: rust(),
                old: "pub struct Claim {\n    pub path: String,\n}",
                new: "pub struct Claim {\n    pub path: String,\n    pub intent: String,\n}",
                lit: "fn make() -> Claim {\n    Claim { path: String::new() }\n}",
                expect: Some("Claim"),
            },
            Case {
                name: "rust: path-qualified literal and shorthand field",
                lang: rust(),
                old: "pub struct Claim {\n    pub path: String,\n}",
                new: "pub struct Claim {\n    pub path: String,\n    pub intent: String,\n}",
                lit: "fn make(path: String) -> Claim {\n    crate::claims::Claim { path }\n}",
                expect: Some("Claim"),
            },
            Case {
                name: "rust: Self literal in the type's impl",
                lang: rust(),
                old: "pub struct Claim {\n    pub path: String,\n}",
                new: "pub struct Claim {\n    pub path: String,\n    pub intent: String,\n}",
                lit: "impl Claim {\n    fn new() -> Self {\n        Self { path: String::new() }\n    }\n}",
                expect: Some("Claim"),
            },
            Case {
                name: "rust: removed field, literal still sets it",
                lang: rust(),
                old: "struct P {\n    x: i32,\n    y: i32,\n}",
                new: "struct P {\n    x: i32,\n}",
                lit: "fn p() -> P {\n    P { x: 1, y: 2 }\n}",
                expect: Some("P"),
            },
            Case {
                name: "go: added field, unkeyed literal",
                lang: Language::Go,
                old: "type P struct {\n\tX int\n}",
                new: "type P struct {\n\tX int\n\tY int\n}",
                lit: "func Make() P {\n\treturn P{1}\n}",
                expect: Some("P"),
            },
            Case {
                name: "go: removed field, keyed literal still sets it",
                lang: Language::Go,
                old: "type P struct {\n\tX, Y int\n}",
                new: "type P struct {\n\tX int\n}",
                lit: "func Make() *P {\n\treturn &P{X: 1, Y: 2}\n}",
                expect: Some("P"),
            },
            Case {
                name: "ts: required property, annotated const",
                lang: Language::TypeScript,
                old: "export interface Claim {\n  path: string;\n}",
                new: "export interface Claim {\n  path: string;\n  intent: string;\n}",
                lit: "export const c: Claim = { path: 'a' };",
                expect: Some("Claim"),
            },
            Case {
                name: "ts: object type alias, satisfies",
                lang: Language::TypeScript,
                old: "type Claim = { path: string };",
                new: "type Claim = { path: string; intent: string };",
                lit: "export const c = { path: 'a' } satisfies Claim;",
                expect: Some("Claim"),
            },
        ]);
    }

    #[test]
    fn ts_class_literals_written_for_the_old_fields_are_reported() {
        run(&[
            Case {
                name: "exported class: required field added",
                lang: Language::TypeScript,
                old: "export class Claim {\n  path: string;\n}",
                new: "export class Claim {\n  path: string;\n  intent: string;\n}",
                lit: "const c: Claim = { path: 'a' };",
                expect: Some("Claim"),
            },
            Case {
                name: "class: field removed",
                lang: Language::TypeScript,
                old: "class Claim {\n  path: string;\n  intent: string;\n}",
                new: "class Claim {\n  path: string;\n}",
                lit: "const c: Claim = { path: 'a', intent: 'b' };",
                expect: Some("Claim"),
            },
            Case {
                name: "class: optional field becomes required",
                lang: Language::TypeScript,
                old: "class Claim {\n  path: string;\n  intent?: string;\n}",
                new: "class Claim {\n  path: string;\n  intent: string;\n}",
                lit: "const c: Claim = { path: 'a' };",
                expect: Some("Claim"),
            },
            Case {
                name: "class: initialized field is required in an object literal",
                lang: Language::TypeScript,
                old: "class Claim {\n  path: string;\n}",
                new: "class Claim {\n  path: string;\n  intent: string = 'new';\n}",
                lit: "const c: Claim = { path: 'a' };",
                expect: Some("Claim"),
            },
            Case {
                name: "class: definite-assignment field is required",
                lang: Language::TypeScript,
                old: "class Claim {\n  path: string;\n}",
                new: "class Claim {\n  path: string;\n  intent!: string;\n}",
                lit: "const c: Claim = { path: 'a' };",
                expect: Some("Claim"),
            },
            Case {
                name: "class: quoted keys are normalized",
                lang: Language::TypeScript,
                old: "class Claim {\n  \"full-name\": string;\n}",
                new: "class Claim {\n  \"full-name\": string;\n  \"intent-flag\": string;\n}",
                lit: "const c: Claim = { 'full-name': 'a' };",
                expect: Some("Claim"),
            },
            Case {
                name: "abstract class",
                lang: Language::TypeScript,
                old: "export abstract class Claim {\n  path: string;\n}",
                new: "export abstract class Claim {\n  path: string;\n  intent: string;\n}",
                lit: "const c: Claim = { path: 'a' };",
                expect: Some("Claim"),
            },
            Case {
                name: "tsx class",
                lang: Language::Tsx,
                old: "export class Claim {\n  path: string;\n}",
                new: "export class Claim {\n  path: string;\n  intent: string;\n}",
                lit: "export const c: Claim = { path: 'a' };",
                expect: Some("Claim"),
            },
            Case {
                name: "an ordinary constructor does not hide field changes",
                lang: Language::TypeScript,
                old: "class Claim {\n  path: string;\n  constructor() {}\n}",
                new: "class Claim {\n  path: string;\n  intent: string;\n  constructor() {}\n}",
                lit: "const c: Claim = { path: 'a' };",
                expect: Some("Claim"),
            },
        ]);
    }

    #[test]
    fn ts_class_literals_that_still_compile_or_are_not_checked() {
        run(&[
            Case {
                name: "class: optional addition",
                lang: Language::TypeScript,
                old: "class Claim {\n  path: string;\n}",
                new: "class Claim {\n  path: string;\n  intent?: string;\n}",
                lit: "const c: Claim = { path: 'a' };",
                expect: None,
            },
            Case {
                name: "class: static field addition",
                lang: Language::TypeScript,
                old: "class Claim {\n  path: string;\n}",
                new: "class Claim {\n  path: string;\n  static intent: string;\n}",
                lit: "const c: Claim = { path: 'a' };",
                expect: None,
            },
            Case {
                name: "class: static method addition",
                lang: Language::TypeScript,
                old: "class Claim {\n  path: string;\n}",
                new: "class Claim {\n  path: string;\n  static make(): void {}\n}",
                lit: "const c: Claim = { path: 'a' };",
                expect: None,
            },
            Case {
                name: "class: ordinary constructor addition",
                lang: Language::TypeScript,
                old: "class Claim {\n  path: string;\n}",
                new: "class Claim {\n  path: string;\n  constructor() {}\n}",
                lit: "const c: Claim = { path: 'a' };",
                expect: None,
            },
            Case {
                name: "class: spread literal",
                lang: Language::TypeScript,
                old: "class Claim {\n  path: string;\n}",
                new: "class Claim {\n  path: string;\n  intent: string;\n}",
                lit: "declare const d: Claim;\nconst c: Claim = { ...d, path: 'a' };",
                expect: None,
            },
            Case {
                name: "class: computed literal key",
                lang: Language::TypeScript,
                old: "class Claim {\n  path: string;\n}",
                new: "class Claim {\n  path: string;\n  intent: string;\n}",
                lit: "declare const key: 'intent';\nconst c: Claim = { path: 'a', [key]: 'b' };",
                expect: None,
            },
            Case {
                name: "class: assertion checks no missing property",
                lang: Language::TypeScript,
                old: "class Claim {\n  path: string;\n}",
                new: "class Claim {\n  path: string;\n  intent: string;\n}",
                lit: "const c = { path: 'a' } as Claim;",
                expect: None,
            },
        ]);
    }

    #[test]
    fn ts_unreadable_class_shapes_are_not_reported() {
        let case = |name, old, new| Case {
            name,
            lang: Language::TypeScript,
            old,
            new,
            lit: "const c: Claim = { path: 'a' };",
            expect: None,
        };
        run(&[
            case(
                "class: inherited fields are unknown",
                "class Claim extends Base {\n  path: string;\n}",
                "class Claim extends Base {\n  path: string;\n  intent: string;\n}",
            ),
            case(
                "class: private field",
                "class Claim {\n  path: string;\n}",
                "class Claim {\n  path: string;\n  private intent: string;\n}",
            ),
            case(
                "class: protected field",
                "class Claim {\n  path: string;\n}",
                "class Claim {\n  path: string;\n  protected intent: string;\n}",
            ),
            case(
                "class: hash-private field",
                "class Claim {\n  path: string;\n}",
                "class Claim {\n  path: string;\n  #intent: string;\n}",
            ),
            case(
                "class: computed declaration",
                "class Claim {\n  path: string;\n}",
                "class Claim {\n  path: string;\n  [key]: string;\n}",
            ),
            case(
                "class: index signature",
                "class Claim {\n  path: string;\n}",
                "class Claim {\n  path: string;\n  [key: string]: unknown;\n}",
            ),
            case(
                "class: instance method",
                "class Claim {\n  path: string;\n}",
                "class Claim {\n  path: string;\n  run(): void {}\n}",
            ),
            case(
                "class: constructor parameter property",
                "class Claim {\n  path: string;\n  constructor(public id: string) {}\n}",
                "class Claim {\n  path: string;\n  intent: string;\n  constructor(public id: string) {}\n}",
            ),
            case(
                "class: readonly constructor parameter property",
                "class Claim {\n  path: string;\n  constructor(readonly id: string) {}\n}",
                "class Claim {\n  path: string;\n  intent: string;\n  constructor(readonly id: string) {}\n}",
            ),
            case(
                "class: conflicting same-name shapes",
                "class Claim {\n  path: string;\n}",
                "class Claim {\n  path: string;\n  intent: string;\n}\ninterface Claim {\n  other: string;\n}",
            ),
        ]);
    }

    #[test]
    fn ts_corrected_class_literal_and_malformed_class_are_not_reported() {
        let old = "class Claim {\n  path: string;\n}\n";
        let new = "class Claim {\n  path: string;\n  intent: string;\n}\n";
        let stale = "const c: Claim = { path: 'a' };\n";
        let corrected = "const c: Claim = { path: 'a', intent: 'b' };\n";
        let theirs = format!("{old}\n{stale}");
        let merged = format!("{new}\n{corrected}");
        let findings = check(Language::TypeScript, old, new, &theirs, &merged);
        assert!(missing(&findings).is_empty(), "{findings:#?}");

        let malformed = format!("class Claim {{\n  path: string;\n  [key: string\n}}\n{stale}");
        let findings = check(Language::TypeScript, old, new, &theirs, &malformed);
        assert!(missing(&findings).is_empty(), "{findings:#?}");
    }

    #[test]
    fn ts_exported_class_and_imported_literal_in_another_file() {
        let old = "export class Claim {\n  path: string;\n}\n";
        let new = "export class Claim {\n  path: string;\n  intent: string;\n}\n";
        let importer = "import { Claim } from './claims';\nconst c: Claim = { path: 'a' };\n";
        let findings = check_merge(&[
            FileVersions {
                path: "src/claims.ts",
                base: old,
                ours: new,
                theirs: old,
                merged: new,
            },
            FileVersions {
                path: "src/use.ts",
                base: "",
                ours: "",
                theirs: importer,
                merged: importer,
            },
        ]);
        let found = missing(&findings);
        assert_eq!(found.len(), 1, "{findings:#?}");
        assert_eq!(found[0].path.as_deref(), Some("src/use.ts"));
        assert_eq!(found[0].symbol, "Claim");
        assert_eq!(found[0].side, Some(MergeSide::Ours));
    }

    /// Bead yonk-p99m: TypeScript literals checked against a type by
    /// position, not by an annotated variable.
    #[test]
    fn ts_literals_passed_returned_or_in_arrays_are_reported() {
        let case = |name, lit| Case {
            name,
            lang: Language::TypeScript,
            old: "export interface Claim {\n  path: string;\n}",
            new: "export interface Claim {\n  path: string;\n  intent: string;\n}",
            lit,
            expect: Some("Claim"),
        };
        run(&[
            case(
                "argument of a function declared in the file",
                "function save(c: Claim): void {}\nsave({ path: 'a' });",
            ),
            case(
                "second argument",
                "function put(k: string, c?: Claim) {}\nput('k', { path: 'a' });",
            ),
            case(
                "argument of an arrow declared below the call",
                "export function run() {\n  save({ path: 'a' });\n}\nconst save = (c: Claim) => c;",
            ),
            case(
                "parenthesized argument",
                "function save(c: Claim): void {}\nsave(({ path: 'a' }));",
            ),
            case(
                "objects of an array argument",
                "function saveAll(cs: Claim[]): void {}\nsaveAll([{ path: 'a' }, { path: 'b' }]);",
            ),
            case(
                "returned from a function declared to return the type",
                "export function make(): Claim {\n  return { path: 'a' };\n}",
            ),
            case(
                "an arrow's object body",
                "export const make = (): Claim => ({ path: 'a' });",
            ),
            case(
                "returned from an async function declared Promise<T>",
                "export async function load(): Promise<Claim> {\n  return { path: 'a' };\n}",
            ),
            case(
                "returned from a method",
                "export class S {\n  make(): Claim {\n    return { path: 'a' };\n  }\n}",
            ),
            case(
                "returned in an array",
                "export function all(): Array<Claim> {\n  return [{ path: 'a' }];\n}",
            ),
            case(
                "nested in an array, annotated const",
                "export const cs: Claim[] = [{ path: 'a' }];",
            ),
            case(
                "nested in an array, satisfies",
                "export const cs = [{ path: 'a' }] satisfies ReadonlyArray<Claim>;",
            ),
        ]);
    }

    #[test]
    fn ts_literals_no_type_checks_are_not_reported() {
        let case = |name, lit| Case {
            name,
            lang: Language::TypeScript,
            old: "export interface Claim {\n  path: string;\n}",
            new: "export interface Claim {\n  path: string;\n  intent: string;\n}",
            lit,
            expect: None,
        };
        run(&[
            case(
                "a method of the same name",
                "function save(c: Claim): void {}\ndeclare const db: { save(x: object): void };\ndb.save({ path: 'a' });",
            ),
            case(
                "an overloaded function",
                "function save(c: Claim): void;\nfunction save(c: string): void;\nfunction save(c: unknown) {}\nsave({ path: 'a' });",
            ),
            case(
                "an argument after a spread",
                "function save(k: string, c: Claim) {}\ndeclare const ks: [string];\nsave(...ks, { path: 'a' });",
            ),
            case(
                "a parameter of another type",
                "function save(k: string, c: Claim) {}\nsave({ path: 'a' } as any, { path: 'b', intent: 'c' } as Claim);",
            ),
            case(
                "a generic parameter",
                "function save<T>(c: T) {}\nsave({ path: 'a' });",
            ),
            case(
                "a function declared in another file",
                "import { save } from './save';\nsave({ path: 'a' });",
            ),
            case(
                "returned without a declared return type",
                "export function make() {\n  return { path: 'a' };\n}",
            ),
            case(
                "returned from an untyped arrow inside a typed function",
                "declare const d: Claim;\nexport function make(): Claim {\n  const f = () => {\n    return { path: 'a' };\n  };\n  f();\n  return d;\n}",
            ),
            case(
                "an async function without Promise<T>",
                "export async function load(): Claim {\n  return { path: 'a' };\n}",
            ),
        ]);
    }

    #[test]
    fn literals_that_still_compile_are_not_reported() {
        run(&[
            Case {
                name: "rust: struct update syntax",
                lang: rust(),
                old: "#[derive(Default)]\npub struct Claim {\n    pub path: String,\n}",
                new: "#[derive(Default)]\npub struct Claim {\n    pub path: String,\n    pub intent: String,\n}",
                lit: "fn make() -> Claim {\n    Claim { path: String::new(), ..Default::default() }\n}",
                expect: None,
            },
            Case {
                name: "rust: tuple struct",
                lang: rust(),
                old: "struct P(i32);",
                new: "struct P(i32, i32);",
                lit: "fn p() -> P {\n    P(1)\n}",
                expect: None,
            },
            Case {
                name: "go: keyed literal may omit the new field",
                lang: Language::Go,
                old: "type P struct {\n\tX int\n}",
                new: "type P struct {\n\tX int\n\tY int\n}",
                lit: "func Make() P {\n\treturn P{X: 1}\n}",
                expect: None,
            },
            Case {
                name: "ts: optional property",
                lang: Language::TypeScript,
                old: "interface Claim {\n  path: string;\n}",
                new: "interface Claim {\n  path: string;\n  intent?: string;\n}",
                lit: "const c: Claim = { path: 'a' };",
                expect: None,
            },
            Case {
                name: "ts: spread",
                lang: Language::TypeScript,
                old: "interface Claim {\n  path: string;\n}",
                new: "interface Claim {\n  path: string;\n  intent: string;\n}",
                lit: "declare const d: Claim;\nconst c: Claim = { ...d, path: 'a' };",
                expect: None,
            },
            Case {
                name: "ts: a type assertion checks no missing property",
                lang: Language::TypeScript,
                old: "interface Claim {\n  path: string;\n}",
                new: "interface Claim {\n  path: string;\n  intent: string;\n}",
                lit: "const c = { path: 'a' } as Claim;",
                expect: None,
            },
            Case {
                name: "ts: interface with extends has unknown fields",
                lang: Language::TypeScript,
                old: "interface Base {\n  id: string;\n}\ninterface Claim extends Base {\n  path: string;\n}",
                new: "interface Base {\n  id: string;\n}\ninterface Claim extends Base {\n  path: string;\n  intent: string;\n}",
                lit: "const c: Claim = { id: 'x', path: 'a' };",
                expect: None,
            },
            Case {
                name: "python is not checked",
                lang: Language::Python,
                old: "class P:\n    x: int",
                new: "class P:\n    x: int\n    y: int",
                lit: "p = P(x=1)",
                expect: None,
            },
        ]);
    }

    #[test]
    fn go_literals_with_an_elided_type() {
        const OLD: &str = "type P struct {\n\tX, Y int\n}";
        const ADDED: &str = "type P struct {\n\tX, Y, Z int\n}";
        const REMOVED: &str = "type P struct {\n\tX int\n}";
        let case = |new, lit, expect| Case {
            name: lit,
            lang: Language::Go,
            old: OLD,
            new,
            lit,
            expect,
        };
        let stale = [
            "var V = []P{{1, 2}}",
            "var V = [1]P{{1, 2}}",
            "var V = [...]P{{1, 2}}",
            "var V = map[string]P{\"a\": {1, 2}}",
            "var V = map[P]string{{1, 2}: \"a\"}",
            "var V = [][]P{{{1, 2}}}",
            "var V = []*P{{1, 2}}",
            "var V = []P{0: {1, 2}}",
            "var V = map[string][]*P{\"a\": {{1, 2}}}",
            "var V = [](P){{1, 2}}",
            "var V = []*(P){{1, 2}}",
            "var V = []pkg.P{{1, 2}}",
            "var V = []P{ /* c */ {1, 2}, // d\n}",
        ];
        let fine = [
            // Keyed: the new field may be left out.
            "var V = []P{{X: 1}}",
            "var V = map[string]P{\"a\": {X: 1}}",
            "var V = map[P]string{{X: 1}: \"a\"}",
            "var V = []*P{{X: 1}}",
            // Written for the new field.
            "var V = []P{{1, 2, 3}}",
            "var V = [1]P{{1, 2, 3}}",
            "var V = [...]P{{1, 2, 3}}",
            "var V = map[string]P{\"a\": {1, 2, 3}}",
            "var V = map[P]string{{1, 2, 3}: \"a\"}",
            "var V = [][]P{{{1, 2, 3}}}",
            "var V = []*P{{1, 2, 3}}",
            // No values, or not a literal of `P`.
            "var V = []P{{}}",
            "var V = []Q{{1, 2}}",
            "var V = []struct{ A, B int }{{1, 2}}",
            "var V = []struct{ A []int }{{[]int{1, 2}}}",
            "var V = map[P][]int{{}: {1, 2}}",
            // Go elides one pointer only: this never compiled.
            "var V = []**P{{1, 2}}",
        ];
        let cases: Vec<Case> = stale
            .into_iter()
            .map(|lit| case(ADDED, lit, Some("P")))
            .chain(fine.into_iter().map(|lit| case(ADDED, lit, None)))
            .chain([case(REMOVED, "var V = []P{{X: 1, Y: 2}}", Some("P"))])
            .collect();
        run(&cases);
    }

    #[test]
    fn go_elided_literals_are_counted_once() {
        let old = "package p\n\ntype P struct {\n\tX, Y int\n}\n";
        let new = "package p\n\ntype P struct {\n\tX, Y, Z int\n}\n";
        for lit in [
            "map[P]P{{1, 2}: {3, 4}}",
            "[]P{P{1, 2}, {3, 4}}",
            "[]*P{&P{1, 2}, {3, 4}}",
            "[][]P{{{1, 2}}, []P{{3, 4}}}",
        ] {
            let with = |ty: &str| format!("{ty}\nvar V = {lit}\n");
            let findings = check(Language::Go, old, new, &with(old), &with(new));
            let found = missing(&findings);
            assert_eq!(found.len(), 1, "{lit}: {findings:#?}");
            assert!(
                found[0].message.contains("added 2 `P` literals"),
                "{lit}: {}",
                found[0].message
            );
        }
    }

    #[test]
    fn deeply_nested_go_literal_does_not_overflow() {
        let old = "package p\n\ntype P struct {\n\tX int\n}\n";
        let new = "package p\n\ntype P struct {\n\tX, Y int\n}\n";
        let n = 300;
        let lit = format!(
            "{}P{}1{}",
            "[]".repeat(n),
            "{".repeat(n + 1),
            "}".repeat(n + 1)
        );
        let with = |ty: &str| format!("{ty}\nvar V = {lit}\n");
        let findings = check(Language::Go, old, new, &with(old), &with(new));
        assert_eq!(missing(&findings).len(), 1, "{findings:#?}");
    }

    #[test]
    fn only_typescript_accepts_any_literal_of_an_empty_type() {
        let ts = |name, old, new, lit, expect| Case {
            name,
            lang: Language::TypeScript,
            old,
            new,
            lit,
            expect,
        };
        let lit = "const p: P = { a: 1 };";
        run(&[
            ts(
                "interface emptied",
                "interface P {\n  a: number;\n}",
                "interface P {}",
                lit,
                None,
            ),
            ts(
                "alias emptied",
                "type P = { a: number };",
                "type P = {};",
                lit,
                None,
            ),
            ts(
                "class emptied",
                "class P {\n  a: number = 1;\n}",
                "class P {}",
                lit,
                None,
            ),
            ts(
                "field added to an empty interface",
                "interface P {}",
                "interface P {\n  b: number;\n}",
                lit,
                Some("P"),
            ),
            Case {
                name: "rust: struct emptied",
                lang: rust(),
                old: "struct P {\n    x: i32,\n}",
                new: "struct P {}",
                lit: "fn p() -> P {\n    P { x: 1 }\n}",
                expect: Some("P"),
            },
            Case {
                name: "go: struct emptied",
                lang: Language::Go,
                old: "type P struct {\n\tX int\n}",
                new: "type P struct{}",
                lit: "func Make() P {\n\treturn P{X: 1}\n}",
                expect: Some("P"),
            },
        ]);
    }

    #[test]
    fn guards_against_unrelated_names_and_resolutions() {
        let r = rust();
        let old = "struct P {\n    x: i32,\n}\n";
        let new = "struct P {\n    x: i32,\n    y: i32,\n}\n";
        let lit = "\nfn p() -> P {\n    P { x: 1 }\n}\n";
        let with = |s: &str| format!("{s}{lit}");

        // The merge kept the old struct (a resolution dropped the field).
        let f = check(r, old, new, &with(old), &with(old));
        assert!(missing(&f).is_empty(), "{f:#?}");

        // Both sides added the same field: nobody's literal is stale.
        let f = check(r, old, new, &with(new), &with(new));
        assert!(missing(&f).is_empty(), "{f:#?}");

        // Base already had a literal of `P` that doesn't fit `P` (another
        // type with the same name): the name is ambiguous.
        let odd = "\nfn q() -> P {\n    P { z: 0 }\n}\n";
        let b = format!("{old}{odd}");
        let o = format!("{new}{odd}");
        let t = format!("{old}{odd}{lit}");
        let m = format!("{new}{odd}{lit}");
        let f = check(r, &b, &o, &t, &m);
        assert!(missing(&f).is_empty(), "{f:#?}");

        // The changing side kept a base literal that its own change left
        // stale: its literals don't fit its own shape, so the name is
        // ambiguous (or the side does not compile on its own).
        let f = check(r, &with(old), &with(new), &with(old), &with(new));
        assert!(missing(&f).is_empty(), "{f:#?}");

        // Merged text with a syntax error: nothing is reported.
        let f = check(r, old, new, &with(old), &format!("{new}{lit}fn ("));
        assert!(missing(&f).is_empty(), "{f:#?}");
    }

    /// Bead yonk-rg6o: two modules declare a struct `P` (with different
    /// fields), one side adds a field to `crate::a::P`, the other adds a
    /// literal in `lit_path` written as `lit`. `expect`: whether the
    /// literal resolves to `crate::a::P` and is reported.
    fn two_ps(lit_path: &str, lit: &str, other: (&str, &str), expect: bool) {
        ps(lit_path, lit, &[other], expect);
    }

    /// `src/a.rs` gains field `y` on ours; theirs adds `lit` at `lit_path`;
    /// `fixed` files are the same in every version.
    fn ps(lit_path: &str, lit: &str, fixed: &[(&str, &str)], expect: bool) {
        ps_at("src/a.rs", lit_path, lit, fixed, expect);
    }

    /// [`ps`] with the changing `P` declared in file `p_path`.
    fn ps_at(p_path: &str, lit_path: &str, lit: &str, fixed: &[(&str, &str)], expect: bool) {
        let old = "pub struct P {\n    pub x: i32,\n}\n";
        let new = "pub struct P {\n    pub x: i32,\n    pub y: i32,\n}\n";
        let mut files = vec![
            FileVersions {
                path: p_path,
                base: old,
                ours: new,
                theirs: old,
                merged: new,
            },
            FileVersions {
                path: lit_path,
                base: "",
                ours: "",
                theirs: lit,
                merged: lit,
            },
        ];
        files.extend(fixed.iter().map(|&(path, src)| FileVersions {
            path,
            base: src,
            ours: src,
            theirs: src,
            merged: src,
        }));
        let findings = check_merge(&files);
        let found = missing(&findings);
        if expect {
            assert_eq!(found.len(), 1, "{lit_path}: {lit}\n{findings:#?}");
            assert_eq!(found[0].path.as_deref(), Some(lit_path));
            assert_eq!(found[0].symbol, "P");
            assert_eq!(found[0].side, Some(MergeSide::Ours));
        } else {
            assert!(found.is_empty(), "{lit_path}: {lit}\n{findings:#?}");
        }
    }

    const OTHER_P: (&str, &str) = ("src/b.rs", "pub struct P {\n    pub a: i32,\n}\n");

    #[test]
    fn same_name_in_two_modules_resolves_by_module_path() {
        let cases = [
            ("src/c.rs", "use crate::a::P;\n\nfn p() -> P {\n    P { x: 1 }\n}\n"),
            ("src/c.rs", "fn p() -> crate::a::P {\n    crate::a::P { x: 1 }\n}\n"),
            ("src/c.rs", "use crate::a;\n\nfn p() -> a::P {\n    a::P { x: 1 }\n}\n"),
            ("src/c.rs", "use crate::a::P as Q;\n\nfn p() -> Q {\n    Q { x: 1 }\n}\n"),
            ("src/c.rs", "use crate::{a::{self, P as Q}, b};\n\nfn p() -> Q {\n    Q { x: 1 }\n}\n"),
            ("src/c.rs", "fn p() -> super::a::P {\n    super::a::P { x: 1 }\n}\n"),
            ("src/c/d.rs", "use super::super::a::P;\n\nfn p() -> P {\n    P { x: 1 }\n}\n"),
            ("src/lib.rs", "fn p() -> a::P {\n    a::P { x: 1 }\n}\n"),
            ("src/lib.rs", "fn p() -> self::a::P {\n    self::a::P { x: 1 }\n}\n"),
            (
                "src/c.rs",
                "mod inner {\n    use crate::a::P;\n\n    fn p() -> P {\n        P { x: 1 }\n    }\n}\n",
            ),
        ];
        for (path, lit) in cases {
            two_ps(path, lit, OTHER_P, true);
        }
    }

    #[test]
    fn same_name_literal_of_the_other_module_or_unresolved_is_skipped() {
        let cases = [
            // The other `P`, which did not change.
            ("src/c.rs", "use crate::b::P;\n\nfn p() -> P {\n    P { a: 1 }\n}\n"),
            ("src/c.rs", "fn p() -> crate::b::P {\n    crate::b::P { a: 1 }\n}\n"),
            // Resolves nowhere: no import at all, a `use` in another
            // module, or a path to a module without a `P`.
            ("src/c.rs", "fn p() -> P {\n    P { x: 1 }\n}\n"),
            (
                "src/c.rs",
                "use crate::a::P;\n\nmod inner {\n    fn p() -> P {\n        P { x: 1 }\n    }\n}\n",
            ),
            ("src/c.rs", "fn p() -> crate::c::P {\n    crate::c::P { x: 1 }\n}\n"),
        ];
        for (path, lit) in cases {
            two_ps(path, lit, OTHER_P, false);
        }
        // A file that declares its own `P` means that one.
        let own = "pub struct P {\n    pub x: i32,\n    pub z: i32,\n}\n";
        let lit = format!("{own}\nfn p() -> P {{\n    P {{ x: 1, z: 2 }}\n}}\n");
        two_ps("src/c.rs", &lit, OTHER_P, false);
    }

    #[test]
    fn same_name_in_two_crates_or_inline_modules_resolves() {
        let old = "pub struct P {\n    pub x: i32,\n}\n";
        let new = "pub struct P {\n    pub x: i32,\n    pub y: i32,\n}\n";
        let other = "pub struct P {\n    pub a: i32,\n}\n";
        let lit = "use core_lib::shapes::P;\n\nfn p() -> P {\n    P { x: 1 }\n}\n";
        let findings = check_merge(&[
            FileVersions {
                path: "crates/core-lib/src/shapes.rs",
                base: old,
                ours: old,
                theirs: new,
                merged: new,
            },
            FileVersions {
                path: "crates/app/src/p.rs",
                base: other,
                ours: other,
                theirs: other,
                merged: other,
            },
            FileVersions {
                path: "crates/app/src/main.rs",
                base: "",
                ours: lit,
                theirs: "",
                merged: lit,
            },
        ]);
        let found = missing(&findings);
        assert_eq!(found.len(), 1, "{findings:#?}");
        assert_eq!(found[0].path.as_deref(), Some("crates/app/src/main.rs"));
        assert_eq!(found[0].side, Some(MergeSide::Theirs));

        // Two inline modules of one file, each with its own `P`.
        let wrap = |a: &str, lit: &str| format!("mod a {{\n{a}}}\n\nmod b {{\n{other}}}\n{lit}");
        let lit = "\nfn p() -> a::P {\n    a::P { x: 1 }\n}\n";
        let (b, o, t, m) = (wrap(old, ""), wrap(new, ""), wrap(old, lit), wrap(new, lit));
        let f = check(rust(), &b, &o, &t, &m);
        assert_eq!(missing(&f).len(), 1, "{f:#?}");
        let lit = "\nfn p() -> b::P {\n    b::P { a: 1 }\n}\n";
        let (b, o, t, m) = (wrap(old, ""), wrap(new, ""), wrap(old, lit), wrap(new, lit));
        let f = check(rust(), &b, &o, &t, &m);
        assert!(missing(&f).is_empty(), "{f:#?}");
    }

    #[test]
    fn same_name_resolves_through_globs_and_re_exports() {
        // (file of the literal, the literal, a fixed `src/lib.rs`)
        let cases = [
            // A glob import of `a`.
            ("src/c.rs", "use crate::a::*;\n\nfn p() -> P {\n    P { x: 1 }\n}\n", ""),
            (
                "src/c.rs",
                "use crate::{a::*, b};\n\nfn p() -> P {\n    P { x: 1 }\n}\n",
                "",
            ),
            // A test module's `use super::*` reaches the parent's import.
            (
                "src/c.rs",
                "use crate::a::P;\n\nmod tests {\n    use super::*;\n\n    fn p() -> P {\n        P { x: 1 }\n    }\n}\n",
                "",
            ),
            // `pub use` re-exports from the crate root.
            ("src/c.rs", "use crate::P;\n\nfn p() -> P {\n    P { x: 1 }\n}\n", "pub use a::P;\n"),
            ("src/c.rs", "fn p() -> crate::P {\n    crate::P { x: 1 }\n}\n", "pub use crate::a::P;\n"),
            ("src/c.rs", "fn p() -> super::P {\n    super::P { x: 1 }\n}\n", "pub use self::a::P;\n"),
            (
                "src/c.rs",
                "use crate::Point;\n\nfn p() -> Point {\n    Point { x: 1 }\n}\n",
                "pub use a::P as Point;\n",
            ),
            ("src/c.rs", "fn p() -> crate::P {\n    crate::P { x: 1 }\n}\n", "pub use a::*;\n"),
            // A prelude module that re-exports, imported by glob.
            (
                "src/c.rs",
                "use crate::prelude::*;\n\nfn p() -> P {\n    P { x: 1 }\n}\n",
                "pub mod prelude {\n    pub use crate::a::P;\n}\n",
            ),
            // The root's own (private) import, seen from a child module.
            ("src/c.rs", "fn p() -> crate::P {\n    crate::P { x: 1 }\n}\n", "use a::P;\n"),
        ];
        for (path, lit, lib) in cases {
            ps(path, lit, &[OTHER_P, ("src/lib.rs", lib)], true);
        }
    }

    #[test]
    fn re_export_added_with_the_literal_resolves_in_that_version() {
        // Theirs adds both the root's `pub use` and the literal that uses it;
        // each version resolves through its own imports.
        let old = "pub struct P {\n    pub x: i32,\n}\n";
        let new = "pub struct P {\n    pub x: i32,\n    pub y: i32,\n}\n";
        let lib = "pub use a::P;\n";
        let lit = "use crate::P;\n\nfn p() -> P {\n    P { x: 1 }\n}\n";
        let (b_path, b_src) = OTHER_P;
        let findings = check_merge(&[
            FileVersions {
                path: "src/a.rs",
                base: old,
                ours: new,
                theirs: old,
                merged: new,
            },
            FileVersions {
                path: b_path,
                base: b_src,
                ours: b_src,
                theirs: b_src,
                merged: b_src,
            },
            FileVersions {
                path: "src/lib.rs",
                base: "",
                ours: "",
                theirs: lib,
                merged: lib,
            },
            FileVersions {
                path: "src/c.rs",
                base: "",
                ours: "",
                theirs: lit,
                merged: lit,
            },
        ]);
        let found = missing(&findings);
        assert_eq!(found.len(), 1, "{findings:#?}");
        assert_eq!(found[0].path.as_deref(), Some("src/c.rs"));
    }

    #[test]
    fn same_name_through_globs_and_re_exports_skips_the_unclear() {
        let cases = [
            // Two globs bring in a `P` each: ambiguous.
            (
                "src/c.rs",
                "use crate::a::*;\nuse crate::b::*;\n\nfn p() -> P {\n    P { x: 1 }\n}\n",
                "",
            ),
            // An explicit `use` shadows the glob: `b`'s `P`, or a `P` from
            // outside the merge.
            (
                "src/c.rs",
                "use crate::b::P;\nuse crate::a::*;\n\nfn p() -> P {\n    P { x: 1 }\n}\n",
                "",
            ),
            (
                "src/c.rs",
                "use other::P;\nuse crate::a::*;\n\nfn p() -> P {\n    P { x: 1 }\n}\n",
                "",
            ),
            // The glob is in another module than the literal.
            (
                "src/c.rs",
                "use crate::a::*;\n\nmod inner {\n    fn p() -> P {\n        P { x: 1 }\n    }\n}\n",
                "",
            ),
            // The root re-exports the other `P`.
            ("src/c.rs", "use crate::P;\n\nfn p() -> P {\n    P { x: 1 }\n}\n", "pub use b::P;\n"),
            // Re-exports of both: ambiguous.
            (
                "src/c.rs",
                "fn p() -> crate::P {\n    crate::P { x: 1 }\n}\n",
                "pub use a::*;\npub use b::*;\n",
            ),
            // A cycle of globs that never reaches a `P`.
            (
                "src/c.rs",
                "mod m {\n    pub use super::*;\n}\nuse m::*;\n\nfn p() -> P {\n    P { x: 1 }\n}\n",
                "",
            ),
            // A `use` that climbs past the crate root.
            ("src/c.rs", "fn p() -> crate::P {\n    crate::P { x: 1 }\n}\n", "pub use super::a::P;\n"),
        ];
        for (path, lit, lib) in cases {
            ps(path, lit, &[OTHER_P, ("src/lib.rs", lib)], false);
        }
    }

    /// Bead yonk-ou0j: a `use` of a module (`pub use a as b;`) is followed
    /// through the rest of a path (`b::P`).
    #[test]
    fn same_name_resolves_through_module_aliases() {
        // (file of the literal, the literal, a fixed `src/lib.rs`)
        let cases = [
            (
                "src/c.rs",
                "fn p() -> crate::q::P {\n    crate::q::P { x: 1 }\n}\n",
                "pub use a as q;\n",
            ),
            (
                "src/c.rs",
                "use crate::q;\n\nfn p() -> q::P {\n    q::P { x: 1 }\n}\n",
                "pub use self::a as q;\n",
            ),
            (
                "src/c.rs",
                "use crate::q::P;\n\nfn p() -> P {\n    P { x: 1 }\n}\n",
                "pub use crate::a as q;\n",
            ),
            (
                "src/c.rs",
                "use crate::q::*;\n\nfn p() -> P {\n    P { x: 1 }\n}\n",
                "pub use a as q;\n",
            ),
            (
                "src/lib.rs",
                "pub use a as q;\n\nfn p() -> q::P {\n    q::P { x: 1 }\n}\n",
                "",
            ),
            // A private import of the module, reached from a child.
            (
                "src/c.rs",
                "fn p() -> super::q::P {\n    super::q::P { x: 1 }\n}\n",
                "use a as q;\n",
            ),
            // An alias of an alias, and an alias inside an inline module.
            (
                "src/c.rs",
                "fn p() -> crate::d::P {\n    crate::d::P { x: 1 }\n}\n",
                "pub use a as q;\npub use q as d;\n",
            ),
            (
                "src/c.rs",
                "fn p() -> crate::m::q::P {\n    crate::m::q::P { x: 1 }\n}\n",
                "pub mod m {\n    pub use crate::a as q;\n}\n",
            ),
            // A module re-exported under its own name by a prelude.
            (
                "src/c.rs",
                "use crate::prelude::a;\n\nfn p() -> a::P {\n    a::P { x: 1 }\n}\n",
                "pub mod prelude {\n    pub use crate::a;\n}\n",
            ),
        ];
        for (path, lit, lib) in cases {
            ps(path, lit, &[OTHER_P, ("src/lib.rs", lib)], true);
        }
    }

    #[test]
    fn module_aliases_that_do_not_lead_to_the_changed_struct_are_skipped() {
        let cases = [
            // The alias names the other `P`'s module.
            (
                "src/c.rs",
                "fn p() -> crate::b2::P {\n    crate::b2::P { x: 1 }\n}\n",
                "pub use b as b2;\n",
            ),
            // A module from outside the merge.
            (
                "src/c.rs",
                "fn p() -> crate::b2::P {\n    crate::b2::P { x: 1 }\n}\n",
                "pub use serde as b2;\n",
            ),
            // Two aliases that name each other: a cycle, never a `P`.
            (
                "src/c.rs",
                "fn p() -> crate::d::P {\n    crate::d::P { x: 1 }\n}\n",
                "pub use self::e as d;\npub use self::d as e;\n",
            ),
            // The alias is in another module than the path reads it from.
            (
                "src/c.rs",
                "fn p() -> crate::b2::P {\n    crate::b2::P { x: 1 }\n}\n",
                "pub mod m {\n    pub use crate::a as b2;\n}\n",
            ),
        ];
        for (path, lit, lib) in cases {
            ps(path, lit, &[OTHER_P, ("src/lib.rs", lib)], false);
        }
    }

    /// Bead yonk-ou0j: `#[path]` moves a file to the module that declares it.
    #[test]
    fn same_name_resolves_through_path_attributes() {
        let lit = "use crate::a::P;\n\nfn p() -> P {\n    P { x: 1 }\n}\n";
        // (file of the changing `P`, fixed files that place it at `crate::a`)
        let cases: [(&str, &[(&str, &str)]); 7] = [
            (
                "src/shapes/point.rs",
                &[("src/lib.rs", "#[path = \"shapes/point.rs\"]\npub mod a;\n")],
            ),
            (
                "src/shapes/point.rs",
                &[(
                    "src/lib.rs",
                    "#[path = \"./shapes/point.rs\"]\npub mod a;\n",
                )],
            ),
            // Other attributes and comments between `#[path]` and `mod`.
            (
                "src/p.rs",
                &[(
                    "src/lib.rs",
                    "#[path = \"p.rs\"]\n// The points.\n#[allow(dead_code)]\npub mod a;\n",
                )],
            ),
            // Relative to the directory of the declaring file, even a
            // non-mod-rs one, and with `..`.
            (
                "src/m/p.rs",
                &[("src/lib.rs", "#[path = \"m/../m/p.rs\"]\npub mod a;\n")],
            ),
            // A child of a file loaded through `#[path]` sits beside it.
            (
                "src/x/a.rs",
                &[
                    (
                        "src/lib.rs",
                        "#[path = \"x/root.rs\"]\npub mod top;\npub use top::a;\n",
                    ),
                    ("src/x/root.rs", "pub mod a;\n"),
                ],
            ),
            (
                "src/x/a/mod.rs",
                &[
                    (
                        "src/lib.rs",
                        "#[path = \"x/root.rs\"]\npub mod top;\npub use top::a;\n",
                    ),
                    ("src/x/root.rs", "pub mod a;\n"),
                ],
            ),
            // Two levels of `#[path]`.
            (
                "src/deep/p.rs",
                &[
                    (
                        "src/lib.rs",
                        "#[path = \"x/root.rs\"]\npub mod top;\npub use top::a;\n",
                    ),
                    ("src/x/root.rs", "#[path = \"../deep/p.rs\"]\npub mod a;\n"),
                ],
            ),
        ];
        for (p_path, fixed) in cases {
            let mut fixed = fixed.to_vec();
            fixed.push(OTHER_P);
            ps_at(p_path, "src/c.rs", lit, &fixed, true);
            // Without the `#[path]` files the `P` is somewhere else.
            let plain: Vec<_> = fixed
                .iter()
                .map(|&(p, s)| (p, if p == "src/lib.rs" { "pub mod a;\n" } else { s }))
                .collect();
            ps_at(p_path, "src/c.rs", lit, &plain, false);
        }
    }

    /// Bead yonk-cvcj: `#[path = "dir"]` on an inline module is the
    /// directory of the file modules declared inside it.
    #[test]
    fn same_name_resolves_through_inline_path_attributes() {
        // (file of the changing `P`, the literal's path to it, the file
        // that declares the modules and its source)
        let cases = [
            (
                "src/x/inner.rs",
                "crate::a::inner",
                "src/lib.rs",
                "#[path = \"x\"]\npub mod a {\n    pub mod inner;\n}\n",
            ),
            (
                "src/x/inner/mod.rs",
                "crate::a::inner",
                "src/lib.rs",
                "#[path = \"x\"]\npub mod a {\n    pub mod inner;\n}\n",
            ),
            // In a non-mod-rs file: no directory of the file's stem.
            (
                "src/x/inner.rs",
                "crate::m::a::inner",
                "src/m.rs",
                "#[path = \"x\"]\npub mod a {\n    pub mod inner;\n}\n",
            ),
            // Below a plain inline module, of a non-mod-rs file.
            (
                "src/m/o/y/inner.rs",
                "crate::m::o::a::inner",
                "src/m.rs",
                "pub mod o {\n    #[path = \"y\"]\n    pub mod a {\n        pub mod inner;\n    }\n}\n",
            ),
            // A plain inline module below it, and a file `#[path]` in it.
            (
                "src/x/i/inner.rs",
                "crate::a::i::inner",
                "src/lib.rs",
                "#[path = \"x\"]\npub mod a {\n    pub mod i {\n        pub mod inner;\n    }\n}\n",
            ),
            (
                "src/x/q.rs",
                "crate::a::inner",
                "src/lib.rs",
                "#[path = \"x\"]\npub mod a {\n    #[path = \"q.rs\"]\n    pub mod inner;\n}\n",
            ),
            (
                "src/x/inner.rs",
                "crate::a::inner",
                "src/lib.rs",
                "#[path = \"../src/./x\"]\npub mod a {\n    pub mod inner;\n}\n",
            ),
        ];
        for (p_path, module, decl_path, decl) in cases {
            let lit = format!("use {module}::P;\n\nfn p() -> P {{\n    P {{ x: 1 }}\n}}\n");
            ps_at(
                p_path,
                "src/c.rs",
                &lit,
                &[OTHER_P, (decl_path, decl)],
                true,
            );
            // Without the inline `#[path]` the file is another module.
            let plain = decl.replace("#[path = \"", "#[doc = \"");
            ps_at(
                p_path,
                "src/c.rs",
                &lit,
                &[OTHER_P, (decl_path, &plain)],
                false,
            );
        }
    }

    /// Bead yonk-cvcj: a module a glob import brings in (`use a::*;` where
    /// `a` has `pub mod b`) is followed through the rest of a path
    /// (`b::P`).
    #[test]
    fn same_name_resolves_through_glob_imported_modules() {
        let other = ("src/o.rs", "pub struct P {\n    pub a: i32,\n}\n");
        // (file of the changing `P`, the literal in `src/c.rs`, a fixed
        // `src/lib.rs`)
        let cases = [
            (
                "src/a/b.rs",
                "use crate::a::*;\n\nfn p() -> b::P {\n    b::P { x: 1 }\n}\n",
                "",
            ),
            (
                "src/a/b/mod.rs",
                "use super::a::*;\n\nfn p() -> b::P {\n    b::P { x: 1 }\n}\n",
                "",
            ),
            // Deeper below the glob-imported module.
            (
                "src/a/b/d.rs",
                "use crate::a::*;\n\nfn p() -> b::d::P {\n    b::d::P { x: 1 }\n}\n",
                "",
            ),
            // In an inline module, and through a `use` of the path.
            (
                "src/a/b.rs",
                "mod inner {\n    use crate::a::*;\n\n    fn p() -> b::P {\n        b::P { x: 1 }\n    }\n}\n",
                "",
            ),
            (
                "src/a/b.rs",
                "use crate::a::*;\nuse b::P;\n\nfn p() -> P {\n    P { x: 1 }\n}\n",
                "",
            ),
            // A glob re-export in the crate root.
            (
                "src/a/b.rs",
                "fn p() -> crate::b::P {\n    crate::b::P { x: 1 }\n}\n",
                "pub use a::*;\n",
            ),
            // A glob of a module brought in by another glob.
            (
                "src/a/b.rs",
                "use crate::*;\nuse b::*;\n\nfn p() -> P {\n    P { x: 1 }\n}\n",
                "pub use a::*;\n",
            ),
        ];
        for (p_path, lit, lib) in cases {
            ps_at(p_path, "src/c.rs", lit, &[other, ("src/lib.rs", lib)], true);
        }
    }

    #[test]
    fn glob_imported_modules_that_do_not_lead_to_the_changed_struct_are_skipped() {
        let other = ("src/o/b.rs", "pub struct P {\n    pub a: i32,\n}\n");
        let cases = [
            // A module of the importing module's own shadows the glob.
            "use crate::a::*;\n\nmod b {}\n\nfn p() -> b::P {\n    b::P { x: 1 }\n}\n",
            "use crate::a::*;\nmod b;\n\nfn p() -> b::P {\n    b::P { x: 1 }\n}\n",
            // Two globs bring in a `b` each: ambiguous.
            "use crate::a::*;\nuse crate::o::*;\n\nfn p() -> b::P {\n    b::P { x: 1 }\n}\n",
            // An explicit `use` of `b` shadows the glob.
            "use crate::a::*;\nuse crate::o::b;\n\nfn p() -> b::P {\n    b::P { x: 1 }\n}\n",
            // The glob brings in the other `b`.
            "use crate::o::*;\n\nfn p() -> b::P {\n    b::P { x: 1 }\n}\n",
            // A glob of an inline module that does not reach `c`.
            "mod inner {\n    use crate::a::*;\n}\n\nfn p() -> b::P {\n    b::P { x: 1 }\n}\n",
            // A cycle of globs.
            "mod m {\n    pub use super::*;\n}\nuse m::*;\n\nfn p() -> b::P {\n    b::P { x: 1 }\n}\n",
        ];
        for lit in cases {
            ps_at("src/a/b.rs", "src/c.rs", lit, &[other], false);
        }
    }

    #[test]
    fn path_attributes_map_files_to_modules() {
        let d = |scope: &'static [&'static str], name, path| ModDecl {
            scope: scope.to_vec(),
            dirs: vec![None; scope.len()],
            name,
            path,
        };
        // With a `#[path = "dir"]` on inline modules of the scope.
        let di =
            |scope: &'static [&'static str], dirs: &[Option<&'static str>], name, path| ModDecl {
                scope: scope.to_vec(),
                dirs: dirs.to_vec(),
                name,
                path,
            };
        // (declaring file, its declarations, other file, its module after)
        type Row = (
            &'static str,
            Vec<ModDecl<'static>>,
            &'static str,
            &'static [&'static str],
        );
        let cases: Vec<Row> = vec![
            (
                "src/lib.rs",
                vec![d(&[], "b", Some("x.rs"))],
                "src/x.rs",
                &["b"],
            ),
            (
                "src/main.rs",
                vec![d(&["o"], "b", Some("x.rs"))],
                "src/o/x.rs",
                &["o", "b"],
            ),
            (
                "src/m.rs",
                vec![d(&[], "b", Some("x.rs"))],
                "src/x.rs",
                &["m", "b"],
            ),
            (
                "src/m.rs",
                vec![d(&["i"], "b", Some("x.rs"))],
                "src/m/i/x.rs",
                &["m", "i", "b"],
            ),
            (
                "src/m/mod.rs",
                vec![d(&["i"], "b", Some("x.rs"))],
                "src/m/i/x.rs",
                &["m", "i", "b"],
            ),
            (
                "src/lib.rs",
                vec![d(&[], "b", Some("..\\src\\x.rs"))],
                "src/x.rs",
                &["b"],
            ),
            // Unchanged: plain `mod` of a file where its path says, a path
            // past the root, or two declarations that disagree.
            ("src/lib.rs", vec![d(&[], "x", None)], "src/x.rs", &["x"]),
            (
                "src/lib.rs",
                vec![d(&[], "b", Some("../../../x.rs"))],
                "src/x.rs",
                &["x"],
            ),
            (
                "src/lib.rs",
                vec![d(&[], "b", Some("x.rs")), d(&[], "c", Some("x.rs"))],
                "src/x.rs",
                &["x"],
            ),
            (
                "src/lib.rs",
                vec![d(&[], "b", Some("/abs/x.rs"))],
                "src/x.rs",
                &["x"],
            ),
            (
                "src/lib.rs",
                vec![d(&[], "b", Some("/src/x.rs"))],
                "src/x.rs",
                &["x"],
            ),
            // Bead yonk-cvcj: `#[path = "dir"]` on inline modules. The
            // directory is relative to the declaring file's directory,
            // without a non-mod-rs file's stem.
            (
                "src/lib.rs",
                vec![di(&["a"], &[Some("x")], "b", None)],
                "src/x/b.rs",
                &["a", "b"],
            ),
            (
                "src/m.rs",
                vec![di(&["a"], &[Some("x")], "b", None)],
                "src/x/b/mod.rs",
                &["m", "a", "b"],
            ),
            (
                "src/m.rs",
                vec![di(&["o", "a"], &[None, Some("y")], "b", None)],
                "src/m/o/y/b.rs",
                &["m", "o", "a", "b"],
            ),
            (
                "src/lib.rs",
                vec![di(&["a", "i"], &[Some("x"), None], "b", Some("q.rs"))],
                "src/x/i/q.rs",
                &["a", "i", "b"],
            ),
            (
                "src/m/mod.rs",
                vec![di(&["a"], &[Some("../x")], "b", None)],
                "src/x/b.rs",
                &["m", "a", "b"],
            ),
            // An absolute directory, or the plain directory of a module
            // whose `#[path]` points elsewhere: unchanged.
            (
                "src/lib.rs",
                vec![di(&["a"], &[Some("/src/x")], "b", None)],
                "src/x/b.rs",
                &["x", "b"],
            ),
            (
                "src/lib.rs",
                vec![di(&["a"], &[Some("y")], "b", None)],
                "src/a/b.rs",
                &["a", "b"],
            ),
        ];
        for (decl_path, ds, path, module) in &cases {
            let decls = vec![
                (Some(*decl_path), ds.iter().collect()),
                (Some(*path), Vec::new()),
            ];
            let mut mods = vec![rust_file(Some(decl_path)), rust_file(Some(path))];
            follow_mod_paths(&decls, &mut mods);
            assert_eq!(mods[1].module, *module, "{decl_path} {ds:?} {path}");
            assert_eq!(mods[1].krate, "src", "{decl_path} {ds:?} {path}");
        }
        // A cycle of `#[path]` declarations ends.
        let a = [d(&[], "b", Some("b.rs"))];
        let b = [d(&[], "a", Some("a.rs"))];
        let decls = vec![
            (Some("src/a.rs"), a.iter().collect()),
            (Some("src/b.rs"), b.iter().collect()),
        ];
        let mut mods = vec![rust_file(Some("src/a.rs")), rust_file(Some("src/b.rs"))];
        follow_mod_paths(&decls, &mut mods);
    }

    #[test]
    fn rust_files_map_to_modules() {
        // (path, crate, crate name, module)
        type Row = (
            Option<&'static str>,
            &'static str,
            Option<&'static str>,
            &'static [&'static str],
        );
        let cases: [Row; 9] = [
            (None, "", None, &[]),
            (Some("src/lib.rs"), "src", None, &[]),
            (Some("src/main.rs"), "src", None, &[]),
            (Some("src/a/b.rs"), "src", None, &["a", "b"]),
            (Some("src/a/mod.rs"), "src", None, &["a"]),
            (
                Some("crates/yonk-core/src/checks/fields.rs"),
                "crates/yonk-core/src",
                Some("yonk_core"),
                &["checks", "fields"],
            ),
            (Some("tests/it.rs"), "tests/it.rs", None, &[]),
            (Some("src/bin/tool.rs"), "src/bin/tool.rs", None, &[]),
            (Some("build.rs"), "build.rs", None, &[]),
        ];
        for (path, krate, name, module) in cases {
            let f = rust_file(path);
            assert_eq!(f.krate, krate, "{path:?}");
            assert_eq!(f.name.as_deref(), name, "{path:?}");
            assert_eq!(f.module, module, "{path:?}");
        }
    }

    /// The dogfood case (#265): one side adds `intent` to `Claim`, the other
    /// adds a new file with a `Claim { .. }` literal that lacks it.
    #[test]
    fn literal_in_a_new_file_on_the_other_side_is_reported_there() {
        let claims_base = "#[derive(Debug, Clone)]\npub struct Claim {\n    pub agent: String,\n    pub paths: Vec<String>,\n}\n";
        let claims_theirs = "#[derive(Debug, Clone)]\npub struct Claim {\n    pub agent: String,\n    pub paths: Vec<String>,\n    /// What the agent means to do.\n    pub intent: Option<String>,\n}\n";
        let hook = "use yonk_core::claims::Claim;\n\npub fn claim(agent: &str) -> Claim {\n    Claim {\n        agent: agent.to_string(),\n        paths: Vec::new(),\n    }\n}\n";
        let findings = check_merge(&[
            FileVersions {
                path: "crates/yonk-core/src/claims.rs",
                base: claims_base,
                ours: claims_base,
                theirs: claims_theirs,
                merged: claims_theirs,
            },
            FileVersions {
                path: "crates/yonk/src/who_hook.rs",
                base: "",
                ours: hook,
                theirs: "",
                merged: hook,
            },
        ]);
        let found = missing(&findings);
        assert_eq!(found.len(), 1, "{findings:#?}");
        let f = found[0];
        assert_eq!(f.path.as_deref(), Some("crates/yonk/src/who_hook.rs"));
        assert_eq!(f.symbol, "Claim");
        assert_eq!(f.side, Some(MergeSide::Theirs));
        assert_eq!(f.kind.label(), "missing-field");
        assert!(
            f.message.contains("theirs added field `intent` to `Claim`")
                && f.message.contains("ours added 1 `Claim` literal"),
            "{}",
            f.message
        );
    }

    /// One cross-file TypeScript merge: the changing side adds `intent` to
    /// `Claim` in `src/claims.ts` (which may also hold `extra`, unchanged);
    /// `lib` is a file of the merge that no side changes (`None`: no such
    /// file); the other side adds `importer` at `importer_path`.
    struct CrossCase {
        name: &'static str,
        extra: &'static str,
        lib: Option<(&'static str, &'static str)>,
        importer_path: &'static str,
        importer: &'static str,
        expect: bool,
    }

    fn run_cross(cases: &[CrossCase]) {
        for c in cases {
            let old = format!(
                "export interface Claim {{\n  path: string;\n}}\n{}",
                c.extra
            );
            let new = format!(
                "export interface Claim {{\n  path: string;\n  intent: string;\n}}\n{}",
                c.extra
            );
            for side in [MergeSide::Ours, MergeSide::Theirs] {
                let (claims_o, claims_t, imp_o, imp_t) = match side {
                    MergeSide::Ours => (new.as_str(), old.as_str(), "", c.importer),
                    MergeSide::Theirs => (old.as_str(), new.as_str(), c.importer, ""),
                };
                let mut files = vec![FileVersions {
                    path: "src/claims.ts",
                    base: &old,
                    ours: claims_o,
                    theirs: claims_t,
                    merged: &new,
                }];
                if let Some((path, src)) = c.lib {
                    files.push(FileVersions {
                        path,
                        base: src,
                        ours: src,
                        theirs: src,
                        merged: src,
                    });
                }
                files.push(FileVersions {
                    path: c.importer_path,
                    base: "",
                    ours: imp_o,
                    theirs: imp_t,
                    merged: c.importer,
                });
                let findings = check_merge(&files);
                let found = missing(&findings);
                if c.expect {
                    assert_eq!(found.len(), 1, "{} ({side:?}): {findings:#?}", c.name);
                    assert_eq!(found[0].symbol, "Claim", "{}", c.name);
                    assert_eq!(found[0].side, Some(side), "{}", c.name);
                    assert_eq!(
                        found[0].path.as_deref(),
                        Some(c.importer_path),
                        "{}",
                        c.name
                    );
                } else {
                    assert!(found.is_empty(), "{} ({side:?}): {findings:#?}", c.name);
                }
            }
        }
    }

    /// Bead yonk-2yvx: a literal passed to a function imported from another
    /// file of the merge is typed by that function's parameter.
    #[test]
    fn ts_arguments_of_functions_imported_from_another_file_are_reported() {
        let save = "import { Claim } from './claims';\nexport function save(c: Claim): void {}\n";
        let case = |name, lib, importer_path, importer| CrossCase {
            name,
            extra: "",
            lib,
            importer_path,
            importer,
            expect: true,
        };
        run_cross(&[
            CrossCase {
                name: "function declared next to the type",
                extra: "export function save(c: Claim): void {}\n",
                lib: None,
                importer_path: "src/use.ts",
                importer: "import { save } from './claims';\nsave({ path: 'a' });\n",
                expect: true,
            },
            case(
                "function in an unchanged file of the merge",
                Some(("src/save.ts", save)),
                "src/use.ts",
                "import { save } from './save';\nsave({ path: 'a' });\n",
            ),
            case(
                "aliased import, `.js` specifier, parent directory",
                Some(("src/save.ts", save)),
                "src/app/use.ts",
                "import { save as store } from '../save.js';\nexport function run() {\n  store({ path: 'a' });\n}\n",
            ),
            case(
                "directory index, tsx importer",
                Some(("src/save/index.ts", save)),
                "src/use.tsx",
                "import { save } from './save';\nsave({ path: 'a' });\n",
            ),
            case(
                "exported arrow, array parameter",
                Some((
                    "src/save.ts",
                    "import { Claim } from './claims';\nexport const saveAll = (cs: Claim[]) => cs;\n",
                )),
                "src/use.ts",
                "import { saveAll } from './save';\nsaveAll([{ path: 'a' }]);\n",
            ),
            case(
                "export list with an alias, second argument",
                Some((
                    "src/save.ts",
                    "import { Claim } from './claims';\nfunction put(k: string, c: Claim) {}\nexport { put as store };\n",
                )),
                "src/use.ts",
                "import { store } from './save';\nstore('k', { path: 'a' });\n",
            ),
            case(
                "declared function",
                Some((
                    "src/save.ts",
                    "import { Claim } from './claims';\nexport declare function save(c: Claim): void;\n",
                )),
                "src/use.ts",
                "import { save } from './save';\nsave({ path: 'a' });\n",
            ),
        ]);
    }

    #[test]
    fn ts_arguments_of_functions_not_resolved_across_files_are_not_reported() {
        let save = "import { Claim } from './claims';\nexport function save(c: Claim): void {}\n";
        let case = |name, lib, importer| CrossCase {
            name,
            extra: "",
            lib,
            importer_path: "src/use.ts",
            importer,
            expect: false,
        };
        run_cross(&[
            case(
                "the module is not a file of the merge",
                None,
                "import { save } from './save';\nsave({ path: 'a' });\n",
            ),
            case(
                "a package import",
                Some(("src/save.ts", save)),
                "import { save } from 'save';\nsave({ path: 'a' });\n",
            ),
            case(
                "the function is not exported",
                Some((
                    "src/save.ts",
                    "import { Claim } from './claims';\nfunction save(c: Claim): void {}\n",
                )),
                "import { save } from './save';\nsave({ path: 'a' });\n",
            ),
            case(
                "a re-export",
                Some((
                    "src/save.ts",
                    "import { Claim } from './claims';\nfunction save(c: Claim): void {}\nexport { save } from './other';\n",
                )),
                "import { save } from './save';\nsave({ path: 'a' });\n",
            ),
            case(
                "a default import",
                Some((
                    "src/save.ts",
                    "import { Claim } from './claims';\nexport default function save(c: Claim): void {}\n",
                )),
                "import save from './save';\nsave({ path: 'a' });\n",
            ),
            case(
                "a namespace import",
                Some(("src/save.ts", save)),
                "import * as s from './save';\ns.save({ path: 'a' });\n",
            ),
            case(
                "an overloaded function",
                Some((
                    "src/save.ts",
                    "import { Claim } from './claims';\nexport function save(c: Claim): void;\nexport function save(c: string): void;\nexport function save(c: unknown) {}\n",
                )),
                "import { save } from './save';\nsave({ path: 'a' });\n",
            ),
            case(
                "a parameter of another type",
                Some((
                    "src/save.ts",
                    "export function save(c: object): void {}\n",
                )),
                "import { save } from './save';\nsave({ path: 'a' });\n",
            ),
            case(
                "another function of the same name in the wrong directory",
                Some(("lib/save.ts", save)),
                "import { save } from './save';\nsave({ path: 'a' });\n",
            ),
            case(
                "a name the file declares itself wins over the import",
                Some(("src/save.ts", save)),
                "import { save as s } from './save';\nfunction save(c: object) {}\nsave({ path: 'a' });\n",
            ),
        ]);
    }

    #[test]
    fn go_literal_in_another_file_of_the_package() {
        let types_base = "package p\n\ntype P struct {\n\tX int\n}\n";
        let types_ours = "package p\n\ntype P struct {\n\tX int\n\tY int\n}\n";
        let use_base = "package p\n\nfunc Zero() int {\n\treturn 0\n}\n";
        let use_theirs =
            "package p\n\nfunc Zero() int {\n\treturn 0\n}\n\nfunc Make() P {\n\treturn P{1}\n}\n";
        let findings = check_merge(&[
            FileVersions {
                path: "p/types.go",
                base: types_base,
                ours: types_ours,
                theirs: types_base,
                merged: types_ours,
            },
            FileVersions {
                path: "p/use.go",
                base: use_base,
                ours: use_base,
                theirs: use_theirs,
                merged: use_theirs,
            },
        ]);
        let found = missing(&findings);
        assert_eq!(found.len(), 1, "{findings:#?}");
        assert_eq!(found[0].path.as_deref(), Some("p/use.go"));
        assert_eq!(found[0].side, Some(MergeSide::Ours));
    }

    /// The first node of `kind` in `src`, parsed as `lang`, handed to `f`.
    #[test]
    fn go_unembedded_only_names_an_embedded_type_one_side_lost() {
        let k = |fields: &str| format!("package a\n\ntype K struct {{\n{fields}\n}}\n");
        let none = || "package a\n".to_string();
        // Base and the changed side, each as the texts of two files.
        let cases = [
            ("named", [k("\tO"), none()], [k("\tP O"), none()], true),
            ("pointer", [k("\t*O"), none()], [k("\tP *O"), none()], true),
            (
                "removed",
                [k("\tO\n\tA int"), none()],
                [k("\tA int"), none()],
                true,
            ),
            (
                "added field",
                [k("\tO"), none()],
                [k("\tO\n\tA int"), none()],
                false,
            ),
            (
                "renamed field",
                [k("\tO\n\tA O"), none()],
                [k("\tO\n\tB O"), none()],
                false,
            ),
            (
                "now a pointer",
                [k("\tO"), none()],
                [k("\t*O"), none()],
                false,
            ),
            ("moved", [k("\tO"), none()], [none(), k("\tO")], false),
            (
                "other package",
                [k("\tb.O"), none()],
                [k("\tP b.O"), none()],
                false,
            ),
            (
                "generic",
                [k("\tO[int]"), none()],
                [k("\tP O[int]"), none()],
                false,
            ),
        ];
        for (name, base, changed, expect) in &cases {
            for side in [MergeSide::Ours, MergeSide::Theirs] {
                let (ours, theirs) = match side {
                    MergeSide::Ours => (changed, base),
                    MergeSide::Theirs => (base, changed),
                };
                let read = |src| {
                    let parsed = crate::parse::parse_with_tree(Language::Go, src).unwrap();
                    collect(Family::Go, &parsed.tree, src).unwrap()
                };
                let rows = [0, 1].map(|i| [base, ours, theirs].map(|v| read(&v[i])));
                let found = go_unembedded(["a/a.go", "a/b.go"].into_iter().zip(&rows));
                let want = GoUnembedded {
                    outer: (("a", "a"), "K"),
                    embedded: "O",
                    side,
                };
                let want = if *expect { vec![want] } else { Vec::new() };
                assert_eq!(found, want, "{name} ({side:?})");
            }
            let read = |src| {
                let parsed = crate::parse::parse_with_tree(Language::Go, src).unwrap();
                collect(Family::Go, &parsed.tree, src).unwrap()
            };
            let rows = [0, 1].map(|i| [base, changed, changed].map(|v| read(&v[i])));
            let found = go_unembedded(["a/a.go", "a/b.go"].into_iter().zip(&rows));
            assert_eq!(found, [], "{name}: both sides");
        }
    }

    fn with_first<R>(lang: Language, src: &str, kind: &str, f: impl FnOnce(Node) -> R) -> R {
        let parsed = crate::parse::parse_with_tree(lang, src).expect("parses");
        let mut stack = vec![parsed.tree.root_node()];
        while let Some(n) = stack.pop() {
            if n.kind() == kind {
                return f(n);
            }
            let mut c = n.walk();
            let children: Vec<Node> = n.children(&mut c).collect();
            stack.extend(children.into_iter().rev());
        }
        panic!("no {kind} in {src:?}");
    }

    /// The shared member readers: names, required flags and embedded
    /// fields, and the shape the check derives from them.
    #[test]
    fn member_readers_name_every_member() {
        // TypeScript: (source, (name, required) per member, shape known)
        type TsCase<'a> = (&'a str, &'a [(Option<&'a str>, bool)], bool);
        let ts: &[TsCase] = &[
            (
                "interface U { id: number; /* c */ \"full-name\"?: string; go(): void }\n",
                &[
                    (Some("id"), true),
                    (Some("full-name"), false),
                    (Some("go"), true),
                ],
                true,
            ),
            (
                "type U = { id: number; [k: string]: unknown }\n",
                &[(Some("id"), true), (None, true)],
                false,
            ),
            (
                "interface U { (x: number): void }\n",
                &[(None, true)],
                false,
            ),
        ];
        for (src, want, known) in ts {
            let kind = if src.starts_with("type") {
                "object_type"
            } else {
                "interface_body"
            };
            with_first(Language::TypeScript, src, kind, |body| {
                let got: Vec<(Option<&str>, bool)> = ts_object_members(body, src)
                    .iter()
                    .map(|m| (m.name, m.required))
                    .collect();
                assert_eq!(&got, want, "{src}");
                let shape = ts_members(body, src);
                assert_eq!(matches!(shape, Shape::Known { .. }), *known, "{src}");
            });
        }

        // Classes use the same names, but the fields check overrides the
        // reader's heads-up-only optionality of initialized fields and drops
        // static members from the instance shape.
        let src = "class U { id: number; \"full-name\"?: string; initialized = 1; definite!: string; static cache: number }\n";
        with_first(Language::TypeScript, src, "class_declaration", |class| {
            let body = class.child_by_field_name("body").expect("class body");
            let got: Vec<(Option<&str>, bool)> = ts_class_fields(body, src)
                .iter()
                .map(|m| (m.name, m.required))
                .collect();
            assert_eq!(
                got,
                [
                    (Some("id"), true),
                    (Some("full-name"), false),
                    (Some("initialized"), false),
                    (Some("definite"), true),
                    (Some("cache"), true),
                ]
            );
            assert_eq!(
                ts_class_shape(class, body, src),
                known(
                    vec!["id", "full-name", "initialized", "definite"],
                    BTreeSet::from(["id", "initialized", "definite"]),
                )
            );
        });
        let src = "class U { [key]: string }\n";
        with_first(Language::TypeScript, src, "class_declaration", |class| {
            let body = class.child_by_field_name("body").expect("class body");
            let got: Vec<(Option<&str>, bool)> = ts_class_fields(body, src)
                .iter()
                .map(|m| (m.name, m.required))
                .collect();
            assert_eq!(got, [(None, true)]);
            assert_eq!(ts_class_shape(class, body, src), Shape::Unknown);
        });

        // Go: one entry per name; embedded fields named after their type.
        let src = "package p\n\ntype S struct {\n\tA, B int\n\t*pkg.Base\n\tC string `json:\"c\"`\n\tGen[int]\n}\n";
        with_first(Language::Go, src, "field_declaration_list", |list| {
            let got: Vec<(Option<&str>, bool)> = go_struct_members(list, src)
                .iter()
                .map(|f| (f.name, f.embedded))
                .collect();
            assert_eq!(
                got,
                [
                    (Some("A"), false),
                    (Some("B"), false),
                    (Some("Base"), true),
                    (Some("C"), false),
                    (Some("Gen"), true),
                ]
            );
        });
    }
}
