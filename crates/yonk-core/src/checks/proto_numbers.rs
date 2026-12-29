//! Two breaks of Protocol Buffers files: one field number given to two fields,
//! one by each side (bead yonk-ef9ju), or a field whose number or name the
//! other side reserved (bead yonk-1lp83.384), and a field or an `rpc` whose
//! message type the other side renamed or removed (beads yonk-1lp83.95 and
//! yonk-1lp83.233).
//!
//! # One number for two fields
//!
//! Two pull requests that each take the next free number of a message, at
//! different places of it, merge without a conflict in git, and protoc then
//! rejects the file. The same goes for two values of an enum without
//! `allow_alias`, and for a number one side uses and the other `reserved`.
//! protoc rejects a field or an enum value with a reserved name (`reserved
//! "d";`, or `reserved d;` in a file with an `edition`) too.
//!
//! The rule: in one message or enum of the merged file, two fields with
//! different names have one number, one side alone added the first and the
//! other side alone added the second; or a field one side alone added has a
//! number, or a name, only the other side reserved. A number or name that
//! clashes in base, ours or theirs already is left alone. Each is one
//! [`FindingKind::DuplicateDefinition`]; a field whose number and name are both
//! reserved gets the one for the number.
//!
//! Yonk has no `.proto` grammar, so a small scanner reads the messages and
//! enums. It gives up on the whole file rather than guess: any statement it
//! doesn't know, conflict markers and template lines yield no findings. Only
//! `.proto` files whose merged text is none of the input versions are read,
//! and the inputs only when the merged file has a clash.
//!
//! Not reported: one field name that both sides added twice, fields of an
//! `extend` block, a number inside an `extensions` range, and a message that
//! one side renamed. Of reserved names: the field of a `group`, a message with
//! a name written with an escape (`"\x64"`), as joined strings (`"a" "b"`) or
//! in the form its syntax doesn't allow, and a field base already had that one
//! side moved while the other deleted it and reserved its name.
//!
//! # A field or an `rpc` of a lost type
//!
//! One side renames or deletes a message or enum, the other adds a field of
//! that type (or gives a field that type), often in another file. Each is one
//! [`FindingKind::BrokenReference`].
//!
//! The rule: the type of a field that only one side has resolves, by protoc's
//! scoping, to one declaration in that side's version. The other side no
//! longer declares it, and no `.proto` file of the merge declares any name the
//! type could stand for. Every file the field's file imports must be in the
//! merge and readable, except the well-known `google/protobuf/` and
//! `google/api/` ones. A type that a side could not resolve on its own, or
//! still uses after it removed the declaration, was broken before the merge.
//!
//! The same goes for a message that is the request or response type of an
//! `rpc`, with or without `stream`: one finding per type of an `rpc`, so one
//! when both are the same. A service that can't be read hides its own `rpc`s
//! only, not the numbers and fields of its file.
//!
//! Not reported: a type when an import is not in the merge or lies under
//! another top directory, a type whose file was deleted, one that moved to a
//! file the field's file doesn't import, the types of `extend` fields, an
//! `rpc` of a service that is defined twice or can't be read, and a type
//! removed from under a field or an `rpc` both sides already had.

use super::{
    has_extension, FileVersions, Finding, FindingKind, MergeSide, BASE, MAX_FILE_BYTES, MERGED,
    OURS, THEIRS,
};
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Deepest nesting of blocks read; a deeper file is not checked.
const MAX_DEPTH: usize = 64;

/// Longest path of a scope (`M.Nested`), in bytes; a file with a longer one is
/// not checked. Every finding repeats the path of its scope.
const MAX_PATH_BYTES: usize = 1_000;

/// Most bytes in the paths of all scopes of one version; a file with more is
/// not checked. Each scope holds a copy of the names around it, so without a
/// cap many messages nested in one with a long name could use up the memory.
const MAX_TOTAL_PATH_BYTES: usize = 1_000_000;

/// Most clashing numbers looked into in one merged file; one with more is not
/// checked, as each costs a pass over the fields of its scope. The same cap
/// goes for reserved names, which are then left out alone.
const MAX_CLASHES: usize = 100;

/// Most fields and `rpc`s of a possibly lost type looked into in one merge.
const MAX_USES: usize = 1_000;

/// Report each number that only the merged version of a `.proto` file gives
/// out twice, each field whose number or name is reserved only there, and each
/// field or `rpc` whose type the merge lost ([`lost_types`]).
pub(super) fn reused_numbers(files: &[FileVersions], out: &mut Vec<Finding>) {
    for f in files {
        if has_extension(f.path, &["proto"]) {
            // `None`: some version can't be read with certainty.
            let _ = check_file(f, out);
        }
    }
    lost_types(files, out);
}

fn check_file(f: &FileVersions, out: &mut Vec<Finding>) -> Option<()> {
    let inputs = [f.base, f.ours, f.theirs];
    if f.merged.is_empty()
        || inputs.contains(&f.merged)
        || f.ours == f.base
        || f.theirs == f.base
        || f.merged.len() > MAX_FILE_BYTES
        || inputs.iter().any(|s| s.len() > MAX_FILE_BYTES)
    {
        return None;
    }
    let merged = scan(f.merged)?;
    let clashes: Vec<(&String, &Scope, i64)> = merged
        .iter()
        .flat_map(|(path, s)| s.clashes().into_iter().map(move |n| (path, s, n)))
        .take(MAX_CLASHES + 1)
        .collect();
    let mut names: Vec<(&String, &Scope, &str)> = merged
        .iter()
        .flat_map(|(path, s)| s.name_clashes().into_iter().map(move |n| (path, s, n)))
        // The field of `group D` is named `d`.
        .filter(|(path, _, name)| !merged.contains_key(&format!("{path}.{name}")))
        .take(MAX_CLASHES + 1)
        .collect();
    if names.len() > MAX_CLASHES {
        names.clear();
    }
    if (clashes.is_empty() && names.is_empty()) || clashes.len() > MAX_CLASHES {
        return None;
    }
    let [base, ours, theirs] = [scan(f.base)?, scan(f.ours)?, scan(f.theirs)?];
    let none = Scope::default();
    let first = out.len();
    for (path, m, n) in clashes {
        let [b, o, t] = [&base, &ours, &theirs].map(|v| v.get(path).unwrap_or(&none));
        let unsure = |s: &Scope| s.ambiguous || s.clashes_on(n);
        if m.ambiguous || [b, o, t].into_iter().any(unsure) {
            continue;
        }
        if let Some((symbol, message)) = clash(path, n, m, b, o, t) {
            out.push(Finding {
                path: Some(f.path.to_owned()),
                kind: FindingKind::DuplicateDefinition,
                symbol,
                side: None,
                message,
            });
        }
    }
    for (path, m, name) in names {
        let [b, o, t] = [&base, &ours, &theirs].map(|v| v.get(path).unwrap_or(&none));
        let Some((symbol, message)) = name_clash(path, name, m, b, o, t) else {
            continue;
        };
        // Its number is reported already.
        if out.iter().skip(first).any(|f| f.symbol == symbol) {
            continue;
        }
        out.push(Finding {
            path: Some(f.path.to_owned()),
            kind: FindingKind::DuplicateDefinition,
            symbol,
            side: None,
            message,
        });
    }
    Some(())
}

/// The symbol and message for number `n`, which clashes in the merged scope
/// `m` and in none of its versions `b`, `o` and `t`, when each side did half.
fn clash(
    path: &str,
    n: i64,
    m: &Scope,
    b: &Scope,
    o: &Scope,
    t: &Scope,
) -> Option<(String, String)> {
    let added =
        |name: &str, x: &Scope, y: &Scope| x.has(name, n) && !y.has(name, n) && !b.has(name, n);
    let names: Vec<&str> = m.named(n).collect();
    let kind = if m.is_enum { "value" } else { "field" };
    if let [first, second] = names[..] {
        let split = |x, y| added(first, x, y) && added(second, y, x);
        let alias = [m, b, o, t].iter().any(|s| s.alias);
        if first != second && !alias && (split(o, t) || split(t, o)) {
            let why = if m.is_enum {
                "protoc rejects that without `allow_alias`"
            } else {
                "protoc rejects that, and a wire format can't undo it"
            };
            return Some((
                format!("{path}.{second}"),
                format!(
                    "both sides gave a {kind} of `{path}` the number {n} \
                     (`{first}` and `{second}`); {why}"
                ),
            ));
        }
    }
    let [name] = names[..] else {
        return None;
    };
    let reserved = |x: &Scope, y: &Scope| added(name, x, y) && y.reserves(n) && !x.reserves(n);
    if !m.reserves(n) || b.reserves(n) || !(reserved(o, t) || reserved(t, o)) {
        return None;
    }
    Some((
        format!("{path}.{name}"),
        format!(
            "one side gave the {kind} `{name}` of `{path}` the number {n}, \
             which the other side made `reserved`; protoc rejects that"
        ),
    ))
}

/// The symbol and message for the field `name`, which the merged scope `m` has
/// and reserves, when one side added the field and the other reserved its name.
fn name_clash(
    path: &str,
    name: &str,
    m: &Scope,
    b: &Scope,
    o: &Scope,
    t: &Scope,
) -> Option<(String, String)> {
    let unsure = |s: &Scope| s.ambiguous || s.names_unclear;
    let broken = |s: &Scope| s.has_name(name) && s.reserves_name(name);
    if [m, b, o, t].into_iter().any(unsure)
        || [b, o, t].into_iter().any(broken)
        || m.fields.iter().filter(|f| f.0 == name).count() != 1
        || b.has_name(name)
        || b.reserves_name(name)
    {
        return None;
    }
    // Neither side has both, so each did its half alone.
    let split = |x: &Scope, y: &Scope| x.has_name(name) && y.reserves_name(name);
    if !(split(o, t) || split(t, o)) {
        return None;
    }
    let kind = if m.is_enum { "value" } else { "field" };
    Some((
        format!("{path}.{name}"),
        format!(
            "one side added the {kind} `{name}` to `{path}`, a name the other side \
             made `reserved`; protoc rejects that"
        ),
    ))
}

// ---------------------------------------------------------------------------
// Lost types

/// Report each field or `rpc` one side added of a type the other side renamed
/// or removed.
fn lost_types(files: &[FileVersions], out: &mut Vec<Finding>) {
    fn read(text: &str) -> Option<ProtoFile<'_>> {
        (text.len() <= MAX_FILE_BYTES)
            .then(|| parse(text))
            .flatten()
    }
    let mut protos: Vec<Proto> = files
        .iter()
        .filter(|f| has_extension(f.path, &["proto"]))
        .map(|f| Proto {
            path: f.path,
            texts: [f.base, f.ours, f.theirs, f.merged],
            read: [read(f.base), None, None, read(f.merged)],
        })
        .collect();
    let lost: HashSet<String> = protos.iter().flat_map(Proto::lost).collect();
    if lost.is_empty() {
        return;
    }
    for f in &mut protos {
        for v in [OURS, THEIRS] {
            f.read[v] = read(f.texts[v]);
        }
    }
    let mut merge = Merge {
        files: &protos,
        closures: HashMap::new(),
    };
    let uses = protos.iter().enumerate().flat_map(|(at, f)| {
        f.clear(MERGED).into_iter().flat_map(move |m| {
            let scopes = m.scopes.iter().filter(|(_, s)| !s.ambiguous);
            let services = m.services.iter().filter(|(_, s)| !s.unclear);
            scopes
                .map(|(path, s)| (path.as_str(), &s.types))
                .chain(services.map(|(name, s)| (*name, &s.types)))
                .flat_map(move |(scope, types)| types.iter().map(move |u| (at, scope, u)))
        })
    });
    for (at, scope, u) in uses
        .filter(|(_, _, u)| lost.contains(last_part(u.ty)))
        .take(MAX_USES)
    {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            out.extend(merge.lost_type(at, scope, u, side));
        }
    }
}

/// The four versions of one `.proto` file.
struct Proto<'a> {
    path: &'a str,
    texts: [&'a str; 4],
    /// `None` when that version can't be read with certainty.
    read: [Option<ProtoFile<'a>>; 4],
}

impl<'a> Proto<'a> {
    /// Version `v`, when its names and imports are certain.
    fn clear(&self, v: usize) -> Option<&ProtoFile<'a>> {
        self.read[v].as_ref().filter(|p| !p.unclear)
    }

    /// The last part of each name base declares and merged may not.
    fn lost(&self) -> Vec<String> {
        let (Some(base), Some(merged)) = (self.clear(BASE), self.clear(MERGED)) else {
            return Vec::new();
        };
        if self.texts[MERGED].is_empty() {
            return Vec::new();
        }
        let moved = base.package != merged.package;
        base.scopes
            .keys()
            .filter(|path| moved || !merged.scopes.contains_key(*path))
            .map(|path| last_part(path).to_owned())
            .collect()
    }

    /// Whether version `v` declares the type `full`, or can't be read and
    /// mentions its name.
    fn may_declare(&self, v: usize, full: &str) -> bool {
        match self.clear(v) {
            Some(p) => p.declared(full).is_some(),
            None => self.texts[v].contains(last_part(full)),
        }
    }

    /// [`Proto::may_declare`] for anything that can have a name inside it: a
    /// type, a service or a package.
    fn may_contain(&self, v: usize, full: &str) -> bool {
        let named = |p: &ProtoFile| {
            let in_package = p.package.strip_prefix(full);
            in_package.is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
                || p.local(full).is_some_and(|n| p.services.contains_key(n))
        };
        self.may_declare(v, full) || self.clear(v).is_some_and(named)
    }
}

/// The files whose names one file sees.
struct Closure {
    files: BTreeSet<usize>,
    /// Whether a well-known import outside the merge was left out.
    skipped: bool,
}

struct Merge<'m, 'a> {
    files: &'m [Proto<'a>],
    /// By file and version; `None` when some visible file is unknown.
    closures: HashMap<(usize, usize), Option<Closure>>,
}

impl Merge<'_, '_> {
    /// The finding for the use `u` in `scope` (for an `rpc`, its service) of
    /// the merged file `at`, when `side` lost its type and the other side
    /// added it.
    fn lost_type(
        &mut self,
        at: usize,
        scope: &str,
        u: &TypeUse,
        side: MergeSide,
    ) -> Option<Finding> {
        let files = self.files;
        let (remover, adder) = (side.version(), side.other().version());
        let file = files.get(at)?;
        let (base, removed) = (file.clear(BASE)?, file.clear(remover)?);
        let (added, merged) = (file.clear(adder)?, file.clear(MERGED)?);
        if !added.uses(scope, u)
            || base.uses(scope, u)
            || removed.uses(scope, u)
            || added.package != merged.package
        {
            return None;
        }
        if u.is_rpc {
            let service = |p: &ProtoFile| p.services.get(scope).is_some_and(|s| s.unclear);
            // protoc finds the method `Req` of the service before the message.
            if [base, removed, added, merged].into_iter().any(service)
                || added.services.get(scope)?.methods.contains(&u.ty)
            {
                return None;
            }
        } else if added.scopes.get(scope)?.ambiguous {
            return None;
        }
        let names = candidates(merged.package, scope, u.ty);
        let may_declare = |v: usize, name: &str| files.iter().any(|f| f.may_declare(v, name));
        if names.iter().any(|n| may_declare(MERGED, n)) {
            return None;
        }
        let google = names.iter().any(|n| n.starts_with("google."));
        let known = |c: &&Closure| !(c.skipped && google);
        self.closure(at, MERGED).filter(known)?;
        let seen = self.closure(at, adder).filter(known)?;
        let mut found = names.iter().enumerate().flat_map(|(depth, name)| {
            seen.files
                .iter()
                .filter_map(|i| files.get(*i))
                .filter(|f| f.may_declare(adder, name))
                .map(move |f| (depth, name, f))
        });
        let (depth, name, home) = found.next()?;
        if found.next().is_some() || may_declare(remover, name) {
            return None;
        }
        // A deleted file may now come from a dependency.
        if home.texts[remover].is_empty() || home.texts[MERGED].is_empty() {
            return None;
        }
        home.clear(remover)?;
        home.clear(MERGED)?;
        let declared = home.clear(adder)?.declared(name)?;
        if declared.ambiguous || home.clear(BASE)?.declared(name)?.ambiguous {
            return None;
        }
        // protoc rejects an `rpc` of an enum: broken before the merge.
        if u.is_rpc && declared.is_enum {
            return None;
        }
        // protoc looks up the first part of `a.B` alone and stops at the
        // innermost one, whether or not that has a `B`. For an `rpc` it also
        // stops at an innermost `B` that is no type.
        let first = match u.ty.split_once('.') {
            Some((first, _)) => Some(first).filter(|first| !first.is_empty()),
            None => u.is_rpc.then_some(u.ty),
        };
        if let Some(first) = first {
            let shadowed = candidates(merged.package, scope, first)
                .iter()
                .take(depth)
                .any(|n| files.iter().any(|f| f.may_contain(adder, n)));
            if shadowed {
                return None;
            }
        }
        if self.still_needs(remover, name) {
            return None;
        }
        let before = file.texts[MERGED].as_bytes().get(..u.offset)?;
        let line = before.iter().filter(|c| **c == b'\n').count() + 1;
        let kind = if declared.is_enum { "enum" } else { "message" };
        let user = if u.is_rpc {
            format!("rpc `{}` with", u.field)
        } else {
            format!("field `{}` of", u.field)
        };
        Some(Finding {
            path: Some(file.path.to_owned()),
            kind: FindingKind::BrokenReference,
            symbol: u.ty.to_owned(),
            side: Some(side),
            message: format!(
                "{} renamed or removed the {kind} `{name}` ({}), but {} added the {user} \
                 that type to `{scope}` (line {line}); protoc rejects that",
                side.name(),
                home.path,
                side.other().name(),
            ),
        })
    }

    /// Whether version `v`, which doesn't declare `name`, has a field or an
    /// `rpc` that only `name` could be the type of, or may have one in a
    /// service that can't be read: then it was broken on its own.
    fn still_needs(&self, v: usize, name: &str) -> bool {
        let last = last_part(name);
        let needs = |package: &str, scope: &str, types: &[TypeUse]| {
            types.iter().filter(|u| last_part(u.ty) == last).any(|u| {
                let names = candidates(package, scope, u.ty);
                names.iter().any(|n| n == name)
                    && !names
                        .iter()
                        .any(|n| self.files.iter().any(|f| f.may_declare(v, n)))
            })
        };
        self.files.iter().any(|f| {
            f.clear(v).is_some_and(|p| {
                let mut scopes = p.scopes.iter();
                let mut services = p.services.iter();
                scopes.any(|(scope, s)| needs(p.package, scope, &s.types))
                    || services.any(|(scope, s)| {
                        needs(p.package, scope, &s.types)
                            || (s.unclear && f.texts[v].contains(last))
                    })
            })
        })
    }

    /// The files version `v` of the file `at` sees: itself, its imports and
    /// what those import publicly.
    fn closure(&mut self, at: usize, v: usize) -> Option<&Closure> {
        let files = self.files;
        self.closures
            .entry((at, v))
            .or_insert_with(|| visible(files, at, v))
            .as_ref()
    }
}

/// [`Merge::closure`]; `None` when it needs a file that is not in the merge
/// or can't be read.
fn visible(files: &[Proto], at: usize, v: usize) -> Option<Closure> {
    let file = files.get(at)?;
    let mut closure = Closure {
        files: BTreeSet::from([at]),
        skipped: false,
    };
    let imports = &file.clear(v)?.imports;
    let mut open: Vec<(&str, &str)> = imports.iter().map(|(i, _)| (file.path, *i)).collect();
    while let Some((from, import)) = open.pop() {
        let mut shown = files
            .iter()
            .enumerate()
            .filter(|(_, f)| imported(from, import, f.path));
        let Some((i, f)) = shown.next() else {
            if import.starts_with("google/protobuf/") || import.starts_with("google/api/") {
                closure.skipped = true;
                continue;
            }
            return None;
        };
        if shown.next().is_some() || f.texts[v].is_empty() {
            return None;
        }
        let read = f.clear(v)?;
        if closure.files.insert(i) {
            let public = read.imports.iter().filter(|(_, public)| *public);
            open.extend(public.map(|(import, _)| (f.path, *import)));
        }
    }
    Some(closure)
}

/// Whether the file `from` may mean the file `shown` by `import`. Import paths
/// start at a root protoc is told; it is taken to be a directory around both
/// files, below which both are in the same top directory. So `v2/b.proto`
/// can't mean `v1/a.proto` by `a.proto`.
fn imported(from: &str, import: &str, shown: &str) -> bool {
    fn top(path: &str) -> Option<&str> {
        path.split_once('/').map(|(dir, _)| dir)
    }
    shown
        .strip_suffix(import)
        .filter(|root| root.is_empty() || root.ends_with('/'))
        .and_then(|root| from.strip_prefix(root))
        .is_some_and(|rest| top(rest) == top(import))
}

/// The full names the type `ty` of a field in the message `scope`, or of an
/// `rpc` in the service `scope`, can stand for, innermost first.
fn candidates(package: &str, scope: &str, ty: &str) -> Vec<String> {
    if let Some(full) = ty.strip_prefix('.') {
        return vec![full.to_owned()];
    }
    let join = |outer: &str, name: &str| match outer {
        "" => name.to_owned(),
        _ => format!("{outer}.{name}"),
    };
    let mut around = join(package, scope);
    let mut names = vec![join(&around, ty)];
    while !around.is_empty() {
        around.truncate(around.rfind('.').unwrap_or(0));
        names.push(join(&around, ty));
    }
    names
}

/// `C` of `a.B.C`.
fn last_part(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

/// What one version of a `.proto` file declares and imports.
#[derive(Debug, Default)]
struct ProtoFile<'a> {
    /// Empty without a `package`.
    package: &'a str,
    /// The import paths, and whether each is `import public`.
    imports: Vec<(&'a str, bool)>,
    /// The messages and enums by their path in the file (`M.Nested`).
    scopes: BTreeMap<String, Scope<'a>>,
    services: BTreeMap<&'a str, Service<'a>>,
    /// Whether the numbers are certain but some type name or import is not.
    unclear: bool,
}

impl<'a> ProtoFile<'a> {
    /// `full` without the package, when it is in that.
    fn local<'n>(&self, full: &'n str) -> Option<&'n str> {
        if self.package.is_empty() {
            return Some(full);
        }
        full.strip_prefix(self.package)?.strip_prefix('.')
    }

    /// The message or enum with the full name `full`.
    fn declared(&self, full: &str) -> Option<&Scope<'a>> {
        self.scopes.get(self.local(full)?)
    }

    /// Whether `scope` has the same field, or `rpc`, of the same type.
    fn uses(&self, scope: &str, u: &TypeUse) -> bool {
        let types = if u.is_rpc {
            self.services.get(scope).map(|s| &s.types)
        } else {
            self.scopes.get(scope).map(|s| &s.types)
        };
        types.is_some_and(|types| types.iter().any(|t| t.field == u.field && t.ty == u.ty))
    }
}

/// A field of a message or enum type, or an `rpc` with a message type.
#[derive(Debug)]
struct TypeUse<'a> {
    /// The name of the field or `rpc`.
    field: &'a str,
    /// The type as written; the value type of a map.
    ty: &'a str,
    /// Where the type starts in the file.
    offset: usize,
    is_rpc: bool,
}

/// The `rpc`s of one service.
#[derive(Debug, Default)]
struct Service<'a> {
    /// The request and response types, in file order; one for an `rpc` that
    /// has the same type twice.
    types: Vec<TypeUse<'a>>,
    methods: Vec<&'a str>,
    /// Whether the file defines it twice, or its body can't be read.
    unclear: bool,
}

const SCALARS: [&str; 15] = [
    "double", "float", "int32", "int64", "uint32", "uint64", "sint32", "sint64", "fixed32",
    "fixed64", "sfixed32", "sfixed64", "bool", "string", "bytes",
];

/// The numbers of one message (with its oneofs) or enum.
#[derive(Debug, Default)]
struct Scope<'a> {
    /// The fields or enum values, in file order.
    fields: Vec<(&'a str, i64)>,
    /// The fields of a message or enum type, in file order.
    types: Vec<TypeUse<'a>>,
    /// The `reserved` ranges, ends included; sorted and disjoint after [`scan`].
    reserved: Vec<(i64, i64)>,
    /// The `reserved` names; sorted after [`scan`].
    reserved_names: Vec<&'a str>,
    /// Whether some `reserved` names can't be read with certainty.
    names_unclear: bool,
    is_enum: bool,
    /// Whether it mentions `allow_alias`.
    alias: bool,
    /// Whether the file defines this path twice.
    ambiguous: bool,
}

impl<'a> Scope<'a> {
    fn has(&self, name: &str, n: i64) -> bool {
        self.fields.contains(&(name, n))
    }

    /// The names of the fields with number `n`.
    fn named(&self, n: i64) -> impl Iterator<Item = &'a str> + '_ {
        self.fields.iter().filter(move |f| f.1 == n).map(|f| f.0)
    }

    fn reserves(&self, n: i64) -> bool {
        let after = self.reserved.partition_point(|(low, _)| *low <= n);
        after
            .checked_sub(1)
            .and_then(|i| self.reserved.get(i))
            .is_some_and(|(_, high)| n <= *high)
    }

    fn has_name(&self, name: &str) -> bool {
        self.fields.iter().any(|f| f.0 == name)
    }

    fn reserves_name(&self, name: &str) -> bool {
        self.reserved_names.binary_search(&name).is_ok()
    }

    /// Every reserved name some field has.
    fn name_clashes(&self) -> Vec<&'a str> {
        if self.reserved_names.is_empty() {
            return Vec::new();
        }
        let names = self.fields.iter().map(|f| f.0);
        let mut found: Vec<&str> = names.filter(|n| self.reserves_name(n)).collect();
        found.sort_unstable();
        found.dedup();
        found
    }

    fn clashes_on(&self, n: i64) -> bool {
        match self.named(n).take(2).count() {
            0 => false,
            1 => self.reserves(n),
            _ => true,
        }
    }

    /// Every number two fields have, or a field and a reserved range.
    fn clashes(&self) -> Vec<i64> {
        let mut numbers: Vec<i64> = self.fields.iter().map(|f| f.1).collect();
        numbers.sort_unstable();
        let mut found: Vec<i64> = numbers
            .windows(2)
            .filter(|w| w[0] == w[1])
            .map(|w| w[0])
            .chain(numbers.iter().copied().filter(|n| self.reserves(*n)))
            .collect();
        found.sort_unstable();
        found.dedup();
        found
    }

    fn sort_reserved(&mut self) {
        self.reserved.sort_unstable();
        self.reserved.dedup_by(|next, kept| {
            let overlap = next.0 <= kept.1;
            if overlap {
                kept.1 = kept.1.max(next.1);
            }
            overlap
        });
        self.reserved_names.sort_unstable();
        self.reserved_names.dedup();
    }
}

// ---------------------------------------------------------------------------
// Scanner

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token<'a> {
    /// An identifier, a keyword or a number.
    Word(&'a str),
    /// A string, as written between the quotes.
    Str(&'a str),
    Punct(u8),
}

/// The tokens of `text`, without comments, and where each starts.
fn tokens(text: &str) -> Option<(Vec<Token<'_>>, Vec<usize>)> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut offsets = Vec::new();
    // A byte order mark is no token.
    let mut i = text.len() - text.strip_prefix('\u{feff}').unwrap_or(text).len();
    while let Some(&c) = b.get(i) {
        let start = i;
        i += 1;
        match c {
            b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c => {}
            b'/' if b.get(i) == Some(&b'/') => {
                let rest = b.get(i..)?;
                i += rest.iter().position(|c| *c == b'\n').unwrap_or(rest.len());
            }
            b'/' if b.get(i) == Some(&b'*') => {
                i += 1;
                i += text.get(i..)?.find("*/")? + 2;
            }
            b'"' | b'\'' => {
                loop {
                    let next = *b.get(i)?;
                    i += 1;
                    match next {
                        b'\n' => return None,
                        b'\\' => {
                            if *b.get(i)? == b'\n' {
                                return None;
                            }
                            i += 1;
                        }
                        _ if next == c => break,
                        _ => {}
                    }
                }
                out.push(Token::Str(text.get(start + 1..i - 1)?));
            }
            b'{' | b'}' | b'[' | b']' | b'(' | b')' | b'<' | b'>' | b';' | b'=' | b',' | b'.'
            | b':' | b'-' | b'+' | b'/' => out.push(Token::Punct(c)),
            _ if is_word(c) => {
                while b.get(i).copied().is_some_and(is_word) {
                    i += 1;
                }
                out.push(Token::Word(text.get(start..i)?));
            }
            _ => return None,
        }
        if out.len() > offsets.len() {
            offsets.push(start);
        }
    }
    Some((out, offsets))
}

fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Block {
    Message,
    /// Its fields are the enclosing message's.
    Oneof,
    Enum,
}

/// The messages and enums of `text` by their path (`M.Nested`); `None` when it
/// can't be read with certainty.
fn scan(text: &str) -> Option<BTreeMap<String, Scope<'_>>> {
    parse(text).map(|file| file.scopes)
}

/// [`scan`], with the package and the imports.
fn parse(text: &str) -> Option<ProtoFile<'_>> {
    if text
        .lines()
        .any(|l| l.starts_with("<<<<<<<") || l.starts_with(">>>>>>>"))
    {
        return None;
    }
    let (tokens, offsets) = tokens(text)?;
    let mut p = Scanner {
        text,
        tokens,
        offsets,
        at: 0,
        open: Vec::new(),
        path_bytes: 0,
        editions: false,
        file: ProtoFile::default(),
    };
    while p.peek().is_some() {
        p.statement()?;
    }
    if !p.open.is_empty() {
        return None;
    }
    p.file.scopes.values_mut().for_each(Scope::sort_reserved);
    Some(p.file)
}

struct Scanner<'a> {
    text: &'a str,
    tokens: Vec<Token<'a>>,
    /// Where each token starts in `text`.
    offsets: Vec<usize>,
    at: usize,
    /// The blocks around the cursor, each with the path of its scope.
    open: Vec<(Block, String)>,
    /// The length of all paths built so far.
    path_bytes: usize,
    /// Whether the file has an `edition`: reserved names are then identifiers,
    /// not strings.
    editions: bool,
    file: ProtoFile<'a>,
}

impl<'a> Scanner<'a> {
    fn peek(&self) -> Option<Token<'a>> {
        self.tokens.get(self.at).copied()
    }

    fn next(&mut self) -> Option<Token<'a>> {
        let token = self.peek()?;
        self.at += 1;
        Some(token)
    }

    fn eat(&mut self, c: u8) -> bool {
        let found = self.peek() == Some(Token::Punct(c));
        self.at += usize::from(found);
        found
    }

    fn expect(&mut self, c: u8) -> Option<()> {
        self.eat(c).then_some(())
    }

    fn name(&mut self) -> Option<&'a str> {
        match self.next()? {
            Token::Word(w) if !w.starts_with(|c: char| c.is_ascii_digit()) => Some(w),
            _ => None,
        }
    }

    /// `2`, `0x2` or `02`, after a `-` when `signed`.
    fn int(&mut self, signed: bool) -> Option<i64> {
        let negative = signed && self.eat(b'-');
        let Token::Word(w) = self.next()? else {
            return None;
        };
        let n = if let Some(hex) = w.strip_prefix("0x").or_else(|| w.strip_prefix("0X")) {
            i64::from_str_radix(hex, 16)
        } else if w.len() > 1 && w.starts_with('0') {
            i64::from_str_radix(w, 8)
        } else {
            w.parse()
        }
        .ok()?;
        Some(if negative { -n } else { n })
    }

    /// The scope the cursor is in.
    fn scope(&mut self) -> Option<&mut Scope<'a>> {
        self.file.scopes.get_mut(&self.open.last()?.1)
    }

    /// Read one statement, or the start or end of a block.
    fn statement(&mut self) -> Option<()> {
        if self.eat(b';') {
            return Some(());
        }
        if self.eat(b'}') {
            return self.open.pop().map(|_| ());
        }
        let word = match self.peek()? {
            Token::Word(w) => w,
            Token::Punct(b'.') => "", // a field of type `.a.B`
            _ => return None,
        };
        let block = self.open.last().map(|(block, _)| *block);
        match (block, word) {
            (None, "import") => self.import(),
            (None, "package") => self.package(),
            (None, "edition") => {
                self.editions = true;
                self.skip_statement()
            }
            (None, "syntax" | "option")
            | (Some(Block::Message), "option" | "extensions")
            | (Some(Block::Oneof), "option") => self.skip_statement(),
            (None | Some(Block::Message), "message") => self.definition(Block::Message),
            (None | Some(Block::Message), "enum") => self.definition(Block::Enum),
            (None, "service") => self.service(),
            (None | Some(Block::Message), "extend") => {
                self.at += 1;
                self.type_name()?;
                self.expect(b'{')?;
                let body = self.at;
                self.skip_to(b'}')?;
                let body = self.tokens.get(body..self.at)?;
                if body.contains(&Token::Word("group")) {
                    // A group declares a message around the `extend`.
                    self.file.unclear = true;
                }
                Some(())
            }
            (None, _) => None,
            (Some(Block::Message), "oneof") => {
                self.at += 1;
                self.name()?;
                self.expect(b'{')?;
                let path = self.open.last()?.1.clone();
                self.open.push((Block::Oneof, path));
                Some(())
            }
            (Some(Block::Message | Block::Enum), "reserved") => self.reserved(block?),
            (Some(Block::Enum), "option") => {
                if self.tokens.get(self.at + 1) == Some(&Token::Word("allow_alias")) {
                    self.scope()?.alias = true;
                }
                self.skip_statement()
            }
            (Some(Block::Enum), _) => {
                let name = self.name()?;
                self.expect(b'=')?;
                let n = self.int(true)?;
                self.field_options()?;
                self.expect(b';')?;
                self.scope()?.fields.push((name, n));
                Some(())
            }
            (Some(Block::Message | Block::Oneof), _) => self.field(),
        }
    }

    /// `import "a.proto";`, maybe `public` or `weak`.
    fn import(&mut self) -> Option<()> {
        let after = |n: usize| self.tokens.get(self.at + n).copied();
        let public = after(1) == Some(Token::Word("public"));
        let word = public || after(1) == Some(Token::Word("weak"));
        match (after(1 + usize::from(word)), after(2 + usize::from(word))) {
            (Some(Token::Str(path)), Some(Token::Punct(b';'))) if !path.contains('\\') => {
                self.file.imports.push((path, public));
            }
            _ => self.file.unclear = true,
        }
        self.skip_statement()
    }

    /// `package a.b;`
    fn package(&mut self) -> Option<()> {
        let start = self.at;
        self.at += 1;
        let name = self
            .type_name()
            .filter(|n| !n.starts_with('.') && self.peek() == Some(Token::Punct(b';')));
        match name {
            Some(name) if self.file.package.is_empty() => self.file.package = name,
            _ => self.file.unclear = true,
        }
        self.at = start;
        self.skip_statement()
    }

    /// `service Name { ... }`. One whose body can't be read is `unclear`, and
    /// the rest of the file is still read.
    fn service(&mut self) -> Option<()> {
        self.at += 1;
        let name = self.type_name()?;
        self.expect(b'{')?;
        let body = self.at;
        self.skip_to(b'}')?;
        let end = self.at;
        let file_unclear = std::mem::replace(&mut self.file.unclear, false);
        self.at = body;
        let read = self.service_body();
        let certain = self.at == end && !self.file.unclear;
        self.file.unclear = file_unclear;
        self.at = end;
        let service = read.filter(|_| certain).unwrap_or_else(|| Service {
            unclear: true,
            ..Service::default()
        });
        match self.file.services.entry(name) {
            Entry::Occupied(mut first) => first.get_mut().unclear = true,
            Entry::Vacant(free) => {
                free.insert(service);
            }
        }
        Some(())
    }

    /// The statements of a service and its `}`.
    fn service_body(&mut self) -> Option<Service<'a>> {
        let mut service = Service::default();
        loop {
            match self.peek()? {
                Token::Punct(b'}') => {
                    self.at += 1;
                    return Some(service);
                }
                Token::Punct(b';') => self.at += 1,
                Token::Word("option") => self.skip_statement()?,
                Token::Word("rpc") => self.rpc(&mut service)?,
                _ => return None,
            }
        }
    }

    /// `rpc Name(stream Type) returns (Type);`, each `stream` optional, with a
    /// block of options in place of the `;` or not.
    fn rpc(&mut self, service: &mut Service<'a>) -> Option<()> {
        self.at += 1;
        let name = self.name()?;
        service.methods.push(name);
        let request = self.rpc_type()?;
        if self.next()? != Token::Word("returns") {
            return None;
        }
        let response = self.rpc_type()?;
        let same = request.0 == response.0;
        let types = std::iter::once(request).chain((!same).then_some(response));
        service.types.extend(
            types
                .filter(|(ty, _)| !SCALARS.contains(ty))
                .map(|(ty, offset)| TypeUse {
                    field: name,
                    ty,
                    offset,
                    is_rpc: true,
                }),
        );
        if self.eat(b'{') {
            return self.skip_to(b'}');
        }
        self.expect(b';')
    }

    /// `(Type)` or `(stream Type)`, and where the type starts.
    fn rpc_type(&mut self) -> Option<(&'a str, usize)> {
        self.expect(b'(')?;
        // protoc takes a leading `stream` for the keyword, even in `stream.A`.
        if self.peek() == Some(Token::Word("stream")) {
            self.at += 1;
        }
        let offset = *self.offsets.get(self.at)?;
        let ty = self.type_name()?;
        self.expect(b')')?;
        Some((ty, offset))
    }

    /// `message Name {` or `enum Name {`.
    fn definition(&mut self, block: Block) -> Option<()> {
        self.at += 1;
        let name = self.name()?;
        self.expect(b'{')?;
        self.enter(block, name)
    }

    /// Open the scope `name`, whose `{` was just read.
    fn enter(&mut self, block: Block, name: &str) -> Option<()> {
        if self.open.len() >= MAX_DEPTH {
            return None;
        }
        let outer = self.open.last().map(|(_, path)| path.as_str());
        // Checked before the path is built.
        let len = outer.map_or(0, |o| o.len() + 1) + name.len();
        self.path_bytes += len;
        if len > MAX_PATH_BYTES || self.path_bytes > MAX_TOTAL_PATH_BYTES {
            return None;
        }
        let path = match outer {
            Some(outer) => format!("{outer}.{name}"),
            None => name.to_owned(),
        };
        match self.file.scopes.get_mut(&path) {
            Some(scope) => scope.ambiguous = true,
            None => {
                let scope = Scope {
                    is_enum: block == Block::Enum,
                    ..Scope::default()
                };
                self.file.scopes.insert(path.clone(), scope);
            }
        }
        self.open.push((block, path));
        Some(())
    }

    /// `[label] type name = 1 [options];` or `[label] group Name = 1 {`.
    fn field(&mut self) -> Option<()> {
        if let Some(Token::Word("optional" | "required" | "repeated")) = self.peek() {
            self.at += 1;
        }
        let is_group = self.peek() == Some(Token::Word("group"));
        let (ty, offset);
        if self.peek() == Some(Token::Word("map"))
            && self.tokens.get(self.at + 1) == Some(&Token::Punct(b'<'))
        {
            self.at += 2;
            self.type_name()?;
            self.expect(b',')?;
            offset = *self.offsets.get(self.at)?;
            ty = self.type_name()?;
            self.expect(b'>')?;
        } else {
            offset = *self.offsets.get(self.at)?;
            ty = self.type_name()?;
        }
        let name = self.name()?;
        self.expect(b'=')?;
        let n = self.int(false)?;
        self.field_options()?;
        let scope = self.scope()?;
        scope.fields.push((name, n));
        if !is_group && !SCALARS.contains(&ty) {
            scope.types.push(TypeUse {
                field: name,
                ty,
                offset,
                is_rpc: false,
            });
        }
        if is_group && self.eat(b'{') {
            return self.enter(Block::Message, name);
        }
        self.expect(b';')
    }

    /// `a`, `a.b` or `.a.b`.
    fn type_name(&mut self) -> Option<&'a str> {
        let start = *self.offsets.get(self.at)?;
        let mut dots = usize::from(self.eat(b'.'));
        let mut last = self.name()?;
        while self.eat(b'.') {
            dots += 1;
            last = self.name()?;
        }
        let end = self.offsets.get(self.at.checked_sub(1)?)? + last.len();
        let name = self.text.get(start..end)?;
        // Whitespace or a comment inside, or too much to look up.
        if dots > MAX_DEPTH
            || name.len() > MAX_PATH_BYTES
            || !name.bytes().all(|c| is_word(c) || c == b'.')
        {
            self.file.unclear = true;
        }
        Some(name)
    }

    fn field_options(&mut self) -> Option<()> {
        if self.eat(b'[') {
            self.skip_to(b']')?;
        }
        Some(())
    }

    /// `reserved 2, 4 to 6, 9 to max;` or `reserved "a", "b";`. Names that
    /// can't be read make the scope's names unclear, not the file unreadable.
    fn reserved(&mut self, block: Block) -> Option<()> {
        self.at += 1;
        let signed = block == Block::Enum;
        let named = match self.peek()? {
            Token::Str(_) => true,
            Token::Word(w) => !w.starts_with(|c: char| c.is_ascii_digit()),
            Token::Punct(_) => false,
        };
        if named {
            let start = self.at;
            let names = self.reserved_names();
            self.at = start;
            let scope = self.scope()?;
            match names {
                Some(names) => scope.reserved_names.extend(names),
                None => scope.names_unclear = true,
            }
            return self.skip_statement();
        }
        loop {
            let low = self.int(signed)?;
            let mut high = low;
            if self.peek() == Some(Token::Word("to")) {
                self.at += 1;
                high = if self.peek() == Some(Token::Word("max")) {
                    self.at += 1;
                    i64::MAX
                } else {
                    self.int(signed)?
                };
            }
            if high < low {
                return None;
            }
            self.scope()?.reserved.push((low, high));
            if !self.eat(b',') {
                return self.expect(b';');
            }
        }
    }

    /// `"a", "b";`, or `a, b;` in a file with an `edition`; `None` for the
    /// other form, a string with an escape and joined strings.
    fn reserved_names(&mut self) -> Option<Vec<&'a str>> {
        let mut names = Vec::new();
        loop {
            names.push(if self.editions {
                self.name()?
            } else {
                match self.next()? {
                    Token::Str(s) if !s.contains('\\') => s,
                    _ => return None,
                }
            });
            if !self.eat(b',') {
                return self.expect(b';').map(|()| names);
            }
        }
    }

    /// Skip past the next `;` outside brackets.
    fn skip_statement(&mut self) -> Option<()> {
        self.skip_to(b';')
    }

    /// Skip past the next `end` outside the brackets opened on the way.
    fn skip_to(&mut self, end: u8) -> Option<()> {
        let mut closers = Vec::new();
        loop {
            let Token::Punct(c) = self.next()? else {
                continue;
            };
            if closers.is_empty() && c == end {
                return Some(());
            }
            match c {
                b'{' => closers.push(b'}'),
                b'[' => closers.push(b']'),
                b'(' => closers.push(b')'),
                b'}' | b']' | b')' if closers.pop() != Some(c) => return None,
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `path: name=number ... | low-high ...` of every scope.
    fn read(text: &str) -> Option<Vec<String>> {
        let scopes = scan(text)?;
        let show = |(path, s): (&String, &Scope)| {
            let mut line = format!("{path}:");
            for (name, n) in &s.fields {
                line.push_str(&format!(" {name}={n}"));
            }
            for (low, high) in &s.reserved {
                line.push_str(&format!(" {low}..{high}"));
            }
            line
        };
        Some(scopes.iter().map(show).collect())
    }

    #[test]
    fn scopes_and_their_numbers() {
        let cases: &[(&str, &[&str])] = &[
            ("", &[]),
            (
                "\u{feff}edition = \"2023\"; package a.b; import public 'x';;",
                &[],
            ),
            (
                "option (a.b) = { c: [1, 2]; d <e: -1.5e+3> }; message M {}",
                &["M:"],
            ),
            (
                "message M { .a.B b = 0x10 [(x) = {y: 1}, z = \";\"]; map<string, .a.B> m = 010; }",
                &["M: b=16 m=8"],
            ),
            (
                "message M { oneof o { option x = 1; string a = 1; group G = 2 { int32 b = 2; } } \
                 repeated group H = 3 { } enum E { A = 0; B = -1 [d = 1]; } message N {} }",
                &["M: a=1 G=2 H=3", "M.E: A=0 B=-1", "M.G: b=2", "M.H:", "M.N:"],
            ),
            (
                "message M { reserved 9, 2, 4 to 6, 5 to 7; reserved \"a\", 'b'; reserved c, d; \
                 extensions 100 to max [declaration = { number: 1 }]; }",
                &["M: 2..2 4..7 9..9"],
            ),
            ("enum E { reserved -3 to -1, 5; A = 0; }", &["E: A=0 -3..-1 5..5"]),
            (
                "service S { rpc A (B) returns (stream C) { option x = 1; } } extend .a.B { int32 c = 2; }",
                &[],
            ),
            (
                "message M { // int32 a = 1;\n /* int32 b = 2; */ int32 c = 3; }",
                &["M: c=3"],
            ),
        ];
        for (text, want) in cases {
            let want = want.iter().map(|s| (*s).to_owned()).collect();
            assert_eq!(read(text), Some(want), "{text:?}");
        }
    }

    #[test]
    fn unreadable_text() {
        let cases = [
            "message M {",
            "message M { } }",
            "message M { int32 a = 1 }",
            "message M { int32 a int32 b = 1; }",
            "message M { a = 1; }",
            "message M { int32 a = -1; }",
            "message M { int32 a = 1.5; }",
            "message M { int32 a = 09; }",
            "message M { int32 a = 0x; }",
            "message M { int32 a = 99999999999999999999; }",
            "message M { int32 a = 1 [x = (]; }",
            "message M { int32 a = 1 { } }",
            "message M { reserved 5 to 2; }",
            "message M { reserved 5 6; }",
            "message M { {{ x }} }",
            "message M { oneof o { reserved 2; } }",
            "enum E { int32 a = 1; }",
            "int32 a = 1;",
            "option a = \"b",
            "option a = \"b\n\";",
            "option a = \"b\\",
            "/* a",
            "/*",
            "\u{e9}",
            "# a",
            "/*\n<<<<<<< ours\n*/",
            "/*\n>>>>>>> theirs\n*/",
        ];
        for text in cases {
            assert_eq!(read(text), None, "{text:?}");
        }
    }

    /// `package | import ... | scope.field:type@offset ...`, and `?` when
    /// unclear.
    fn names(text: &str) -> String {
        let file = parse(text).expect(text);
        let mut line = format!("{} |", file.package);
        for (path, public) in &file.imports {
            line.push_str(&format!(" {path}{}", if *public { "!" } else { "" }));
        }
        line.push_str(" |");
        for (scope, s) in &file.scopes {
            for u in &s.types {
                assert!(text[u.offset..].starts_with(u.ty), "{text:?}");
                line.push_str(&format!(" {scope}.{}:{}", u.field, u.ty));
            }
        }
        line.push_str(if file.unclear { " ?" } else { "" });
        line
    }

    #[test]
    fn packages_imports_and_types() {
        let long = "a".repeat(MAX_PATH_BYTES + 1);
        let deep = "a.".repeat(MAX_DEPTH + 1) + "b";
        let cases: &[(&str, &str)] = &[
            ("", " | |"),
            (
                "\u{feff}package a.b; import 'x'; import public \"y/z\"; import weak \"w\";",
                "a.b | x y/z! w |",
            ),
            (
                "message M { int32 a = 1; A b = 2; repeated .p.B c = 3; map<string, C.D> d = 4; \
                 map<int32, bytes> e = 5; oneof o { E f = 6; } optional group G = 7 { F g = 1; } }",
                " | | M.b:A M.c:.p.B M.d:C.D M.f:E M.G.g:F",
            ),
            ("import \"a\" \"b\";", " | | ?"),
            ("import option \"a\";", " | | ?"),
            ("import \"a\\x2e\";", " | | ?"),
            ("package a; package b;", "a | | ?"),
            ("package .a;", " | | ?"),
            ("package a . b;", "a . b | | ?"),
            (&format!("package {long};"), &format!("{long} | | ?")),
            (&format!("package {deep};"), &format!("{deep} | | ?")),
            (
                "message M { a /* x */ .B b = 1; }",
                " | | M.b:a /* x */ .B ?",
            ),
            ("extend A { optional group G = 1 { } }", " | | ?"),
            ("extend A { optional B b = 1; }", " | |"),
        ];
        for (text, want) in cases {
            assert_eq!(names(text), *want, "{text:?}");
        }
    }

    #[test]
    fn services_and_their_types() {
        /// `rpc:type@offset ...` of the service `S`, whose body is `body`.
        fn service(body: &str) -> Option<String> {
            let text = format!("service S {{{body}}}\nmessage M {{ int32 x = 1; }}\n");
            let file = parse(&text).expect("the rest of the file is read");
            assert!(!file.unclear, "{body}");
            assert!(file.scopes["M"].has("x", 1), "{body}");
            let s = &file.services["S"];
            let show = |u: &TypeUse| {
                assert!(u.is_rpc && text[u.offset..].starts_with(u.ty), "{body}");
                format!("{}:{}@{}", u.field, u.ty, u.offset - "service S {".len())
            };
            let types: Vec<String> = s.types.iter().map(show).collect();
            (!s.unclear).then(|| types.join(" "))
        }
        let cases: &[(&str, Option<&str>)] = &[
            ("", Some("")),
            (";;", Some("")),
            ("rpc L(A) returns (B);", Some("L:A@6 L:B@18")),
            ("rpc L ( A ) returns(B){}", Some("L:A@8 L:B@20")),
            ("rpc L(A) returns (A);", Some("L:A@6")),
            ("rpc L(stream A) returns (stream A);", Some("L:A@13")),
            (
                "rpc L(stream a.B) returns (.a.B);",
                Some("L:a.B@13 L:.a.B@27"),
            ),
            ("rpc L(stream.p.A) returns (B);", Some("L:.p.A@12 L:B@27")),
            ("rpc L(streamA) returns (B);", Some("L:streamA@6 L:B@24")),
            ("rpc L(string) returns (B);", Some("L:B@23")),
            (
                "option (o) = { a: 1 }; rpc L(A) returns (A) { option (h) = { get: \"/}\" }; };",
                Some("L:A@29"),
            ),
            (
                "rpc L(A) returns (A); rpc M(A) returns (A);",
                Some("L:A@6 M:A@28"),
            ),
            ("rpc L(A) returns (B)", None),
            ("rpc L(A);", None),
            ("rpc L(A) return (B);", None),
            ("rpc L() returns (B);", None),
            ("rpc L(stream) returns (B);", None),
            ("rpc L(A B) returns (B);", None),
            ("rpc L(a . B) returns (B);", None),
            ("rpc (A) returns (B);", None),
            ("rpc 1(A) returns (B);", None),
            ("stream L(A, B);", None),
            ("rpc L(A) returns (B); message N {}", None),
            ("option", None),
        ];
        for (body, want) in cases {
            assert_eq!(service(body).as_deref(), *want, "{body}");
        }
        // Defined twice; what made the file unclear before stays.
        let rpc = "service S { rpc L(A) returns (B); }\n";
        let twice = rpc.repeat(2);
        let twice = parse(&twice).expect("read");
        assert!(twice.services["S"].unclear && !twice.unclear);
        let import = format!("import \"a\" \"b\";\n{rpc}");
        let import = parse(&import).expect("read");
        assert!(import.unclear && !import.services["S"].unclear);
    }

    #[test]
    fn names_a_type_can_stand_for() {
        let cases: &[(&str, &str, &str, &[&str])] = &[
            ("", "B", "A", &["B.A", "A"]),
            ("p.q", "B", "A", &["p.q.B.A", "p.q.A", "p.A", "A"]),
            ("p", "B.C", "A.N", &["p.B.C.A.N", "p.B.A.N", "p.A.N", "A.N"]),
            ("p", "B", ".q.A", &["q.A"]),
        ];
        for (package, scope, ty, want) in cases {
            assert_eq!(candidates(package, scope, ty), *want);
        }
    }

    #[test]
    fn files_an_import_can_mean() {
        let cases = [
            ("b.proto", "a.proto", "a.proto", true),
            ("x/b.proto", "a.proto", "x/a.proto", true),
            ("x/b.proto", "x/a.proto", "x/a.proto", true),
            ("r/x/b.proto", "x/a.proto", "r/x/a.proto", true),
            ("r/x/y/b.proto", "x/a.proto", "r/x/a.proto", true),
            ("v2/b.proto", "a.proto", "v1/a.proto", false),
            ("v2/b.proto", "a.proto", "a.proto", false),
            ("b.proto", "a.proto", "ba.proto", false),
            ("b.proto", "a.proto", "x/a.proto", false),
            ("r/y/b.proto", "x/a.proto", "r/x/a.proto", false),
            ("b.proto", "", "a.proto", false),
        ];
        for (from, import, shown, want) in cases {
            assert_eq!(
                imported(from, import, shown),
                want,
                "{from} {import} {shown}"
            );
        }
    }

    #[test]
    fn nesting_is_bounded() {
        let deep = |n: usize| "message M {".repeat(n) + &"}".repeat(n);
        assert_eq!(read(&deep(MAX_DEPTH)).map(|s| s.len()), Some(MAX_DEPTH));
        assert_eq!(read(&deep(MAX_DEPTH + 1)), None);
        assert_eq!(read(&deep(50_000)), None);
    }

    /// A message with a name of `name` bytes around `nested` small ones.
    fn long_paths(name: usize, nested: usize) -> String {
        let inner: String = (0..nested)
            .map(|i| format!("message N{i:05} {{}}\n"))
            .collect();
        format!("message {} {{\n{inner}}}\n", "M".repeat(name))
    }

    #[test]
    fn the_length_of_paths_is_bounded() {
        let scopes = |name, nested| scan(&long_paths(name, nested)).map(|s| s.len());
        // Hundreds of megabytes to gigabytes of paths, from under 1 MB of text.
        assert_eq!(scopes(500_000, 24_000), None);
        assert_eq!(scopes(MAX_PATH_BYTES - 7, 40_000), None);
        // One path: `.N00000` is 7 bytes.
        assert_eq!(scopes(MAX_PATH_BYTES - 7, 1), Some(2));
        assert_eq!(scopes(MAX_PATH_BYTES - 6, 1), None);
        // All paths: 993 bytes for the outer one, 1,000 for each nested one.
        let fits = (MAX_TOTAL_PATH_BYTES - (MAX_PATH_BYTES - 7)) / MAX_PATH_BYTES;
        assert_eq!(scopes(MAX_PATH_BYTES - 7, fits), Some(fits + 1));
        assert_eq!(scopes(MAX_PATH_BYTES - 7, fits + 1), None);
    }

    #[test]
    fn a_file_with_too_many_clashes_is_not_checked() {
        let findings = |n: usize| {
            let side = |name: &str| -> String {
                (1..=n)
                    .map(|i| format!("int32 {name}{i} = {i};\n"))
                    .collect()
            };
            let text = |body: &str| format!("message M {{\n{body}}}\n");
            let (a, b) = (side("a"), side("b"));
            let mut out = Vec::new();
            let file = FileVersions {
                path: "m.proto",
                base: &text(""),
                ours: &text(&a),
                theirs: &text(&b),
                merged: &text(&format!("{a}{b}")),
            };
            reused_numbers(&[file], &mut out);
            out.len()
        };
        assert_eq!(findings(MAX_CLASHES), MAX_CLASHES);
        assert_eq!(findings(MAX_CLASHES + 1), 0);
    }
}
