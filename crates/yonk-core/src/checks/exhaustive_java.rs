//! Part of check 5, [`FindingKind::MissingField`]: one side adds a constant to
//! a Java enum, the other adds a `switch` expression that lists the old
//! constants and has no `default`. Git merges this cleanly, but the result does
//! not compile (`the switch expression does not cover all possible input
//! values`). The same for a sealed interface that gains a type in `permits`, and
//! a `switch` with a type pattern (`case A a`) for each old one.
//!
//! # What counts
//!
//! In one version of the merge's files, a `switch` is *bad* when it is an
//! expression, all its labels are constants of the enum its selector has as
//! type, and they miss a constant the enum has in that version. An enum is
//! reported only when no `switch` on it is bad in base, ours or theirs, and one
//! that the other side added is in the merged text, for constants that exactly
//! one side added.
//!
//! The selector is `k` or `this.k`: a parameter, local, `for` variable or own
//! field written with the enum's name, in a method or constructor. It may also be
//! `F.get()`: a static method of a type `F` of the merge, the only `get` there,
//! whose written return type is the enum. The same for a sealed interface.
//!
//! For a sealed interface, the names in `permits` are the constants. Three things
//! differ. A pattern `switch` must cover them all as a statement too. The old
//! types need not be in the merge's files, if the pattern and `permits` surely
//! name the same one. The new type must be, with all its supertypes: a case for
//! one of those would cover it.
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out: a `switch` that may be a statement, which may leave constants out; one
//! with a `default`, a guard, a record pattern or a `null`; a selector whose
//! type is not written (`var`, any other call, a lambda parameter) or that is
//! bound more than once in the method; a call of an overloaded method, also when
//! a supertype has the other one or is not seen, or on a name that may be a
//! variable; an enum name that may mean another type
//! (declared twice, a type parameter, imported from elsewhere, or in a type
//! with a supertype not seen, whose member types are in scope); a file with a
//! syntax error.
//!
//! A type in another file is found as in the `results_java` module.
//!
//! # Known misses
//!
//! - A `switch` expression that is the result of an arm (`case A -> switch
//!   (k) { .. };`): the grammar reads it as a statement there.
//! - One in a field or static initializer, a compact constructor, or an
//!   anonymous or local class.
//! - A selector that is a record component, an inherited field, a typed lambda
//!   parameter, or written with a qualified type.
//! - A call written `get()`, `p.F.get()`, `k.get()` or `F.get().other()`; one of
//!   a private or inherited method, of one with a qualified return type or
//!   variable arguments, or of an enum's own `valueOf`; one in a file with
//!   `import static x.*`; one of a type whose file is not in the merge, or of a
//!   nested type from another file.
//! - An enum from `import q.*`, and a nested one used in another file, also
//!   with `import p.Outer.K`.
//! - A `switch` that also has a constant the first side removed or renamed.
//! - A sealed interface without `permits` or with type parameters, and a sealed
//!   class.
//! - A type written with a qualified name in `permits` or in a pattern.
//! - A new permitted type that is sealed itself (cases for its own subtypes may
//!   cover it), or has a supertype not seen.
//!
//! # Cost
//!
//! No tree is read unless the texts show that one side added a word to the
//! constants of an enum or the `permits` of an interface, and that the other
//! changed a `switch` in a Java file with that type's name, or in one with
//! `switch (F.get(`, where some Java file has `K get(`. Then one walk of
//! each Java file of the merged text, and of the input versions only when a
//! `switch` there is bad.

// Reading Java is a trimmed twin of `results_java`: `Version`, `Type`, `Place`,
// `declared`, `binders` and the functions after it. Fix a bug in both.

use super::{FileAnalysis, Finding, FindingKind, MergeSide, RepoFiles, BASE, MERGED, OURS, THEIRS};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// JDK types without member types: package, name.
const PLAIN: &[(&str, &str)] = &[
    ("java.lang", "Object"),
    ("java.lang", "Runnable"),
    ("java.lang", "Comparable"),
    ("java.lang", "Cloneable"),
    ("java.lang", "AutoCloseable"),
    ("java.lang", "Iterable"),
    ("java.io", "Serializable"),
    ("java.io", "Closeable"),
    ("java.util.concurrent", "Callable"),
];

/// The file that declares an enum or a sealed interface, and its name.
type EnumId<'a> = (usize, &'a str);

/// A `switch`: its file, its type with the types around it, its method, and
/// the constants it covers.
type Key<'a> = (usize, String, &'a str, BTreeSet<&'a str>);

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    _repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let files: Vec<&FileAnalysis> = files.iter().filter(|f| f.lang.name() == "java").collect();
    let mut enums = candidates(&files);
    if enums.is_empty() {
        return;
    }
    let version = |v: usize| Version::new(&files, opaque, v);
    let Some(merged) = version(MERGED) else {
        return;
    };
    let bad = merged.bad();
    enums.retain(|e| bad.contains(e));
    if enums.is_empty() {
        return;
    }
    let (Some(base), Some(ours), Some(theirs)) = (version(BASE), version(OURS), version(THEIRS))
    else {
        return;
    };
    for v in [&base, &ours, &theirs] {
        // Broken before the merge.
        let bad = v.bad();
        enums.retain(|e| !bad.contains(e));
    }
    for id in enums {
        let sides = [
            (MergeSide::Ours, &ours, &theirs),
            (MergeSide::Theirs, &theirs, &ours),
        ];
        for (side, grown, other) in sides {
            let Some((constants, counts)) = stale(id, [&base, grown, other, &merged]) else {
                continue;
            };
            for (file, count) in counts {
                out.push(Finding {
                    path: files.get(file).and_then(|f| f.path).map(str::to_string),
                    kind: FindingKind::MissingField,
                    symbol: id.1.to_string(),
                    side: Some(side),
                    message: match merged.is_sealed(id) {
                        true => sealed_message(id.1, side, &constants, count),
                        false => message(id.1, side, &constants, count),
                    },
                });
            }
        }
    }
}

/// The constants only `grown` added to the enum and the merge kept, and by file
/// how many `switch`es the `other` side added that lack just those.
fn stale<'a>(
    id: EnumId<'a>,
    [base, grown, other, merged]: [&Version<'a, '_>; 4],
) -> Option<(BTreeSet<&'a str>, BTreeMap<usize, usize>)> {
    let mut added = merged.constants(id)?.clone();
    let (new, kept, old) = (
        grown.constants(id)?,
        other.constants(id)?,
        base.constants(id)?,
    );
    added.retain(|c| new.contains(c) && !kept.contains(c) && !old.contains(c));
    if added.is_empty() {
        return None;
    }
    let none = BTreeSet::new();
    let (before, after) = (base.lacking(id, &none), other.lacking(id, &none));
    let mut counts = BTreeMap::new();
    for (key, count) in merged.lacking(id, &added) {
        let uncovered = |name: &&'a str| merged.surely_uncovered(id, name, &key.3);
        if merged.is_sealed(id) && !added.iter().all(uncovered) {
            continue;
        }
        let of = |found: &BTreeMap<Key, usize>| found.get(&key).copied().unwrap_or_default();
        let count = count.min(of(&after).saturating_sub(of(&before)));
        if count > 0 {
            *counts.entry(key.0).or_default() += count;
        }
    }
    Some((added, counts))
}

fn message(name: &str, side: MergeSide, added: &BTreeSet<&str>, count: usize) -> String {
    let names: Vec<String> = added.iter().map(|n| format!("`{n}`")).collect();
    let (constants, it) = match names.len() {
        1 => ("constant", "it"),
        _ => ("constants", "every one of them"),
    };
    let (expressions, cover) = match count {
        1 => ("expression", "doesn't"),
        _ => ("expressions", "don't"),
    };
    format!(
        "`{name}` gained {constants} {} in {}, but {count} `switch` {expressions} from {} {cover} \
         cover {it}",
        names.join(", "),
        side.name(),
        side.other().name(),
    )
}

fn sealed_message(name: &str, side: MergeSide, added: &BTreeSet<&str>, count: usize) -> String {
    let names: Vec<String> = added.iter().map(|n| format!("`{n}`")).collect();
    let (subtypes, it) = match names.len() {
        1 => ("subtype", "it"),
        _ => ("subtypes", "every one of them"),
    };
    let (switches, cover) = match count {
        1 => ("`switch`", "doesn't"),
        _ => ("`switch`es", "don't"),
    };
    format!(
        "`{name}` gained permitted {subtypes} {} in {}, but {count} {switches} from {} {cover} \
         cover {it}",
        names.join(", "),
        side.name(),
        side.other().name(),
    )
}

// ---------------------------------------------------------------- Text

/// The enums and sealed interfaces to which one side seems to have added a
/// constant or a permitted type, when the other side changed a `switch` in a
/// file with that name. Reads no tree.
fn candidates<'a>(files: &[&FileAnalysis<'a>]) -> BTreeSet<EnumId<'a>> {
    let mut out = BTreeSet::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (s, o) = (side.version(), side.other().version());
        // The other side's texts with a new `switch`, and the methods those
        // switch on, once they are needed.
        let mut changed: Option<(Vec<&str>, HashSet<&str>)> = None;
        for (file, f) in files.iter().enumerate() {
            let [base, new, other] = [BASE, s, o].map(|v| f.src[v]);
            let both = |word: &str| base.contains(word) && new.contains(word);
            if new == base || !(both("enum") || both("permits")) {
                continue;
            }
            let (old, new) = (tokens(base), tokens(new));
            let (old, new) = (listed_words(&old), listed_words(&new));
            if old == new {
                continue;
            }
            let other = tokens(other);
            let other = listed_words(&other);
            for (name, words) in new {
                let (Some(old), Some(other)) = (old.get(name), other.get(name)) else {
                    continue;
                };
                if words.iter().all(|w| old.contains(w) || other.contains(w)) {
                    continue;
                }
                let (texts, methods) = changed.get_or_insert_with(|| {
                    let texts: Vec<&str> = files
                        .iter()
                        .filter(|f| has_new_switch(f.src[BASE], f.src[o]))
                        .map(|f| f.src[o])
                        .collect();
                    let methods = texts.iter().flat_map(|text| switched_calls(text));
                    let methods = methods.collect();
                    (texts, methods)
                });
                if texts.iter().any(|text| text.contains(name))
                    || files.iter().any(|f| returns(f.src[o], name, methods))
                {
                    out.insert((file, name));
                }
            }
        }
    }
    out
}

/// The `m` of each `switch (F.m(` in `text`.
fn switched_calls(text: &str) -> Vec<&str> {
    let tokens = tokens(text);
    let calls = tokens.windows(6).filter_map(|w| match *w {
        ["switch", "(", _, ".", method, "("] => Some(method),
        _ => None,
    });
    calls.collect()
}

/// Whether `text` seems to declare one of `methods` with the return type `name`.
fn returns(text: &str, name: &str, methods: &HashSet<&str>) -> bool {
    text.contains(name)
        && methods.iter().any(|m| text.contains(m))
        && tokens(text)
            .windows(3)
            .any(|w| w[0] == name && methods.contains(w[1]) && w[2] == "(")
}

/// Whether `new` has a `switch` that `old` lacks, by its tokens and the one
/// before it.
fn has_new_switch(old: &str, new: &str) -> bool {
    if new == old || !new.contains("switch") {
        return false;
    }
    let (old, new) = (tokens(old), tokens(new));
    // By count: a new one may be a copy of an old one.
    let mut left: HashMap<&[&str], usize> = HashMap::new();
    for s in switches(&old) {
        *left.entry(s).or_default() += 1;
    }
    switches(&new).into_iter().any(|s| match left.get_mut(s) {
        Some(n) if *n > 0 => {
            *n -= 1;
            false
        }
        _ => true,
    })
}

/// The tokens of each `switch` that is not inside another one, from the token
/// before it to its closing brace.
fn switches<'t, 's>(tokens: &'t [&'s str]) -> Vec<&'t [&'s str]> {
    let mut out = Vec::new();
    let mut start = None;
    let mut depth = 0usize;
    for (i, token) in tokens.iter().enumerate() {
        match (*token, start) {
            ("switch", None) => start = Some(i.saturating_sub(1)),
            ("{", Some(_)) => depth += 1,
            ("}", Some(from)) => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    out.extend(tokens.get(from..=i));
                    start = None;
                }
            }
            _ => {}
        }
    }
    // One that is never closed.
    out.extend(start.and_then(|from| tokens.get(from..)));
    out
}

/// The words that look like constants of each enum, by its name. Only a first
/// look: the syntax trees decide.
fn enum_words<'s>(tokens: &[&'s str]) -> BTreeMap<&'s str, BTreeSet<&'s str>> {
    let mut out: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (i, _) in tokens.iter().enumerate().filter(|(_, t)| **t == "enum") {
        let mut rest = tokens.iter().skip(i + 1).copied();
        let Some(name) = rest.next().filter(|t| t.starts_with(is_word)) else {
            continue;
        };
        let words = out.entry(name).or_default();
        let mut depth = 1usize;
        let mut last = "{";
        for token in rest.skip_while(|t| *t != "{").skip(1) {
            match token {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => depth -= 1,
                ";" if depth == 1 => break,
                _ if depth == 1 && token.starts_with(is_word) && !matches!(last, "@" | ".") => {
                    words.insert(token);
                }
                _ => {}
            }
            if depth == 0 {
                break;
            }
            last = token;
        }
    }
    out
}

/// The names in the `permits` clause of each interface, by its name. Only a
/// first look, as [`enum_words`].
fn permitted_words<'s>(tokens: &[&'s str]) -> BTreeMap<&'s str, BTreeSet<&'s str>> {
    let mut out: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (i, _) in tokens
        .iter()
        .enumerate()
        .filter(|(_, t)| **t == "interface")
    {
        let mut rest = tokens.iter().skip(i + 1).copied();
        let Some(name) = rest.next().filter(|t| t.starts_with(is_word)) else {
            continue;
        };
        let mut head = rest.take_while(|t| *t != "{");
        if head.any(|t| t == "permits") {
            let words = head.filter(|t| t.starts_with(is_word));
            out.entry(name).or_default().extend(words);
        }
    }
    out
}

/// [`enum_words`] and [`permitted_words`].
fn listed_words<'s>(tokens: &[&'s str]) -> BTreeMap<&'s str, BTreeSet<&'s str>> {
    let mut out = enum_words(tokens);
    for (name, words) in permitted_words(tokens) {
        out.entry(name).or_default().extend(words);
    }
    out
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '$')
}

/// The words and the single signs of a Java text, without comments, strings
/// and characters.
fn tokens(src: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = src;
    while let Some(c) = rest.chars().next() {
        let len = if rest.starts_with("//") {
            rest.find('\n').unwrap_or(rest.len())
        } else if let Some(comment) = rest.strip_prefix("/*") {
            comment.find("*/").map_or(rest.len(), |i| i + 4)
        } else if let Some(block) = rest.strip_prefix("\"\"\"") {
            3 + quoted(block, "\"\"\"")
        } else if c == '"' {
            1 + quoted(rest.get(1..).unwrap_or(""), "\"")
        } else if c == '\'' {
            1 + quoted(rest.get(1..).unwrap_or(""), "'")
        } else {
            let len = match is_word(c) {
                true => rest.find(|c| !is_word(c)).unwrap_or(rest.len()),
                false => c.len_utf8(),
            };
            out.extend(rest.get(..len).filter(|_| !c.is_whitespace()));
            len
        };
        rest = rest.get(len..).unwrap_or("");
    }
    out
}

/// The length of a literal up to and with its closing `quote`. One of a single
/// character ends with its line at the latest.
fn quoted(text: &str, quote: &str) -> usize {
    let mut escaped = false;
    for (i, c) in text.char_indices() {
        if c == '\n' && quote.len() == 1 {
            return i;
        }
        if !escaped && text.get(i..).is_some_and(|t| t.starts_with(quote)) {
            return i + quote.len();
        }
        escaped = !escaped && c == '\\';
    }
    text.len()
}

// ---------------------------------------------------------------- Trees

/// A type as written in one place.
#[derive(Debug, Clone, Copy)]
struct TypeRef<'a> {
    /// Without type arguments; with dots when qualified.
    text: &'a str,
    file: usize,
    at: usize,
    /// The type whose body the place is in.
    within: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Enum,
    /// A sealed interface without type parameters whose `permits` has only
    /// simple names.
    Sealed,
    /// Another class, interface, record or annotation type.
    Other,
    /// The body of an anonymous class or enum constant.
    Body,
}

/// A type one version of a file declares.
struct Type<'a> {
    file: usize,
    /// Empty for a body without a name.
    name: &'a str,
    kind: Kind,
    top_level: bool,
    /// Top-level, or a member of such a type: not local or anonymous.
    named: bool,
    /// Where its simple name reaches it.
    scope: Range<usize>,
    /// The type whose body it is in.
    outer: Option<usize>,
    superclass: Option<Option<TypeRef<'a>>>,
    interfaces: Vec<Option<TypeRef<'a>>>,
    /// The type of each field it declares itself; `None` for a form not read,
    /// an enum constant, a constant of an interface and a record component.
    fields: HashMap<&'a str, Option<TypeRef<'a>>>,
    /// The methods it declares itself, by name; `None` for an overloaded one
    /// and one that [`method`] doesn't follow.
    methods: HashMap<&'a str, Option<Method<'a>>>,
    /// Those of an enum, or the names a [`Kind::Sealed`] permits.
    constants: BTreeSet<&'a str>,
    /// The types a [`Kind::Sealed`] permits.
    permits: Vec<TypeRef<'a>>,
    /// Whether it has the modifier `sealed`, of any kind.
    sealed: bool,
}

/// A static method that is not private.
#[derive(Clone, Copy)]
struct Method<'a> {
    returns: TypeRef<'a>,
    argc: usize,
}

/// A call `F.m(..)` that a `switch` selects on.
struct Call<'a> {
    /// `F`.
    receiver: TypeRef<'a>,
    method: &'a str,
    argc: usize,
}

/// A `switch` whose labels are all constants, and that is an expression, or
/// whose labels are all type patterns.
struct Switch<'a> {
    file: usize,
    /// The type it is in.
    ty: usize,
    /// The method or constructor it is in.
    method: &'a str,
    /// The constants, or the names of the types in the patterns.
    covered: BTreeSet<&'a str>,
    patterns: Vec<TypeRef<'a>>,
    /// The qualifiers of the constants (`K` in `case K.A`).
    qualifiers: Vec<&'a str>,
}

/// The names one version of a file binds, besides its types.
#[derive(Default)]
struct Names<'a> {
    /// The source tree the file is in; `None` without a path.
    root: Option<&'a str>,
    package: Option<&'a str>,
    /// Single imports: the simple name, the full path.
    imports: Vec<(&'a str, &'a str)>,
    /// `p` of each `import p.*`.
    globs: Vec<&'a str>,
    /// The simple names of single static imports.
    static_names: Vec<&'a str>,
    /// Whether there is an `import static p.K.*`.
    static_glob: bool,
    type_params: HashSet<&'a str>,
}

impl<'a> Names<'a> {
    /// The package a type `name` that the merge doesn't show is in, by the
    /// file's single imports or else its own package (inside, `None` for the
    /// unnamed one). `None` if that is unclear.
    fn package_of(&self, name: &str) -> Option<Option<&'a str>> {
        if self.type_params.contains(name) {
            return None;
        }
        let mut paths = self.imports.iter().filter(|(n, _)| *n == name).map(|i| i.1);
        let Some(path) = paths.next() else {
            return Some(self.package);
        };
        let same = paths.all(|p| p == path);
        same.then(|| path.rsplit_once('.').map(|(package, _)| package))
    }
}

/// One version of all Java files of the merge.
struct Version<'a, 'o> {
    opaque: &'o [&'o str],
    files: Vec<Names<'a>>,
    types: Vec<Type<'a>>,
    by_name: HashMap<&'a str, Vec<usize>>,
    /// Each with the type of what it switches on.
    switches: Vec<(Switch<'a>, TypeRef<'a>)>,
    /// Those on a call, until all files are read: then in `switches`, if the
    /// call's type is known.
    calls: Vec<(Switch<'a>, Call<'a>)>,
    /// The answers of [`may_be_opaque`](Self::may_be_opaque), by name.
    looked_up: RefCell<HashMap<String, bool>>,
}

impl<'a, 'o> Version<'a, 'o> {
    /// `None` if a file has no tree or a syntax error.
    fn new(files: &[&FileAnalysis<'a>], opaque: &'o [&'o str], v: usize) -> Option<Self> {
        let mut out = Version {
            opaque,
            files: Vec::with_capacity(files.len()),
            types: Vec::new(),
            by_name: HashMap::new(),
            switches: Vec::new(),
            calls: Vec::new(),
            looked_up: RefCell::default(),
        };
        for (file, f) in files.iter().enumerate() {
            let src = *f.src.get(v)?;
            let mut bound = out.read(file, &*f.tree(v)?, src)?;
            bound.root = f.path.map(|path| source_root(path, bound.package));
            out.files.push(bound);
        }
        for (t, ty) in out.types.iter().enumerate() {
            if !ty.name.is_empty() {
                out.by_name.entry(ty.name).or_default().push(t);
            }
        }
        for (switch, call) in std::mem::take(&mut out.calls) {
            if let Some(ty) = out.returned(&call) {
                out.switches.push((switch, ty));
            }
        }
        Some(out)
    }

    /// The constants of the enum `id`, or the names the sealed interface `id`
    /// permits, if no other type has its name.
    fn constants(&self, id: EnumId) -> Option<&BTreeSet<&'a str>> {
        Some(&self.listing(id)?.constants)
    }

    fn is_sealed(&self, id: EnumId) -> bool {
        self.listing(id).is_some_and(|ty| ty.kind == Kind::Sealed)
    }

    /// The enum or sealed interface `id`, if no other type has its name.
    fn listing(&self, (file, name): EnumId) -> Option<&Type<'a>> {
        let &[t] = self.by_name.get(name)?.as_slice() else {
            return None;
        };
        let ty = self.types.get(t)?;
        let lists = matches!(ty.kind, Kind::Enum | Kind::Sealed);
        (ty.file == file && lists && !self.may_be_opaque(name)).then_some(ty)
    }

    /// The enum or sealed interface `switch` surely is on, and the constants or
    /// permitted types it leaves out. `None` also when it has a label that is
    /// not one of them.
    fn left_out(
        &self,
        (switch, on): &(Switch<'a>, TypeRef<'a>),
    ) -> Option<(EnumId<'a>, BTreeSet<&'a str>)> {
        let ty = self.types.get(self.resolve(on)?)?;
        let sure = match ty.kind {
            Kind::Enum => {
                switch.patterns.is_empty()
                    && switch.covered.is_subset(&ty.constants)
                    && switch.qualifiers.iter().all(|q| *q == ty.name)
            }
            Kind::Sealed => {
                let permitted = |pattern: &TypeRef| {
                    let mut permits = ty.permits.iter();
                    permits
                        .find(|p| p.text == pattern.text)
                        .is_some_and(|p| self.same_type(pattern, p))
                };
                !switch.patterns.is_empty() && switch.patterns.iter().all(permitted)
            }
            Kind::Other | Kind::Body => false,
        };
        sure.then(|| {
            let missing = ty.constants.difference(&switch.covered).copied();
            ((ty.file, ty.name), missing.collect())
        })
    }

    /// Whether the `pattern` and the `permit` of a sealed interface, with the
    /// same simple name, surely mean the same type. The merge need not show it:
    /// an unchanged file may not be among the merge's.
    fn same_type(&self, pattern: &TypeRef, permit: &TypeRef) -> bool {
        let name = permit.text;
        if self.by_name.contains_key(name) {
            let found = self.resolve(permit);
            return found.is_some() && found == self.resolve(pattern);
        }
        if self.may_be_opaque(name)
            || !self.shows_supertypes(permit.within)
            || !self.shows_supertypes(pattern.within)
        {
            return false;
        }
        let (Some(here), Some(there)) = (self.files.get(pattern.file), self.files.get(permit.file))
        else {
            return false;
        };
        // Without an import, a package has the type before an `import q.*`. The
        // interface's file must tell which of the two it is.
        if !there.globs.is_empty() && !there.imports.iter().any(|(n, _)| *n == name) {
            return false;
        }
        let from = there.package_of(name);
        from.is_some() && from == here.package_of(name)
    }

    /// Whether the merge shows the type `name` that the sealed interface `id`
    /// permits, and that no case for a type in `covered` covers it.
    fn surely_uncovered(&self, id: EnumId<'a>, name: &str, covered: &BTreeSet<&'a str>) -> bool {
        let uncovered = || {
            let interface = self.listing(id)?;
            let permit = interface.permits.iter().find(|p| p.text == name)?;
            let b = self.resolve(permit)?;
            let ty = self.types.get(b)?;
            let implements = ty.interfaces.iter().flatten().any(|up| {
                let up = self.resolve(up).and_then(|t| self.types.get(t));
                up.is_some_and(|up| (up.file, up.name) == id)
            });
            let mut around = self.around(Some(b))?.into_iter();
            let clear = around.all(|t| {
                let up = self.types.get(t);
                up.is_some_and(|up| !covered.contains(up.name))
            });
            // Cases for the subtypes of a sealed one may cover it.
            Some(implements && !ty.sealed && clear)
        };
        uncovered() == Some(true)
    }

    /// The enums with a `switch` that leaves a constant out.
    fn bad(&self) -> HashSet<EnumId<'a>> {
        let found = self.switches.iter().filter_map(|s| self.left_out(s));
        found
            .filter(|(_, missing)| !missing.is_empty())
            .map(|(id, _)| id)
            .collect()
    }

    /// How many `switch`es on the enum `id` leave out just the constants
    /// `missing`.
    fn lacking(&self, id: EnumId<'a>, missing: &BTreeSet<&'a str>) -> BTreeMap<Key<'a>, usize> {
        let mut out = BTreeMap::new();
        for found in &self.switches {
            let Some((on, left_out)) = self.left_out(found) else {
                continue;
            };
            if on == id && left_out == *missing {
                let s = &found.0;
                let key = (s.file, self.path(s.ty), s.method, s.covered.clone());
                *out.entry(key).or_default() += 1;
            }
        }
        out
    }

    /// The written return type of the method that `call` surely calls.
    fn returned(&self, call: &Call<'a>) -> Option<TypeRef<'a>> {
        let f = self.resolve(&call.receiver)?;
        if self.may_be_variable(&call.receiver) {
            return None;
        }
        let ty = self.types.get(f)?;
        // Java adds a `valueOf` to every enum.
        if ty.kind == Kind::Enum && call.method == "valueOf" {
            return None;
        }
        let method = (*ty.methods.get(call.method)?)?;
        let overloads = |t: usize| {
            let up = self.types.get(t);
            t != f && up.map_or(true, |up| up.methods.contains_key(call.method))
        };
        let clear = !self.around(Some(f))?.into_iter().any(overloads);
        (clear && method.argc == call.argc).then_some(method.returns)
    }

    /// Whether a field or static import in scope at `of` may have its name:
    /// Java then takes the name for the variable, not the type.
    fn may_be_variable(&self, of: &TypeRef) -> bool {
        let Some(here) = self.files.get(of.file) else {
            return true;
        };
        if here.static_glob || here.static_names.contains(&of.text) {
            return true;
        }
        let Some(around) = self.around(of.within) else {
            return true;
        };
        around
            .into_iter()
            .filter_map(|t| self.types.get(t))
            .any(|ty| ty.fields.contains_key(of.text))
    }

    /// The names of the type and those around it, innermost first.
    fn path(&self, t: usize) -> String {
        let mut out = String::new();
        let mut next = self.types.get(t);
        while let Some(ty) = next {
            out.push_str(ty.name);
            out.push('.');
            next = ty.outer.and_then(|o| self.types.get(o));
        }
        out
    }

    /// Whether `of` means the JDK type `package.name`.
    fn is_jdk(&self, of: &TypeRef, package: &str, name: &str) -> bool {
        let is_full = |path: &str| {
            path.strip_suffix(name)
                .and_then(|p| p.strip_suffix('.'))
                .is_some_and(|p| p == package)
        };
        if of.text != name {
            return is_full(of.text);
        }
        let Some(here) = self.files.get(of.file) else {
            return false;
        };
        if here.type_params.contains(name)
            || self.by_name.contains_key(name)
            || self.may_be_opaque(name)
        {
            return false;
        }
        let mut imports = here.imports.iter().filter(|(n, _)| *n == name).peekable();
        if imports.peek().is_some() {
            return imports.all(|(_, path)| is_full(path));
        }
        package == "java.lang" || here.globs.contains(&package)
    }

    /// Whether a file that can't be read may declare the type `name`.
    fn may_be_opaque(&self, name: &str) -> bool {
        if self.opaque.is_empty() {
            return false;
        }
        if let Some(&known) = self.looked_up.borrow().get(name) {
            return known;
        }
        let words = ["class", "interface", "enum", "record"];
        let found = words.iter().any(|word| {
            let text = format!("{word} {name}");
            self.opaque.iter().any(|o| o.contains(&text))
        });
        self.looked_up.borrow_mut().insert(name.to_string(), found);
        found
    }

    /// The type of the merge that `of` means, if that is certain.
    fn resolve(&self, of: &TypeRef) -> Option<usize> {
        let t = self.lookup(of)?;
        (!self.may_be_opaque(of.text) && self.shows_supertypes(of.within)).then_some(t)
    }

    /// [`resolve`](Self::resolve), if no type not seen is around `of`.
    fn lookup(&self, of: &TypeRef) -> Option<usize> {
        let &[t] = self.by_name.get(of.text)?.as_slice() else {
            return None;
        };
        let ty = self.types.get(t)?;
        let here = self.files.get(of.file)?;
        if here.type_params.contains(of.text) {
            return None;
        }
        if ty.file == of.file {
            return ty.scope.contains(&of.at).then_some(t);
        }
        let there = self.files.get(ty.file)?;
        if !sees(here.root?, there.root?) {
            return None;
        }
        let mut imports = here
            .imports
            .iter()
            .filter(|(n, _)| *n == of.text)
            .peekable();
        let found = if imports.peek().is_some() {
            // Nothing can import from the unnamed package.
            let full = format!("{}.{}", there.package?, of.text);
            imports.all(|(_, path)| *path == full)
        } else {
            // Two files without a package are in the same one here: `sees`
            // found them in one directory, or in a module and its tests.
            here.package == there.package
        };
        (ty.top_level && found).then_some(t)
    }

    /// Whether the merge shows every supertype of `t` and of the types around
    /// it. The member types of one it doesn't show would be in scope.
    fn shows_supertypes(&self, t: Option<usize>) -> bool {
        self.around(t).is_some()
    }

    /// `t`, the types around it and the supertypes of all of them, without
    /// those of [`PLAIN`]. `None` if the merge doesn't show one.
    fn around(&self, t: Option<usize>) -> Option<Vec<usize>> {
        let mut out = Vec::new();
        let mut todo: Vec<usize> = t.into_iter().collect();
        let mut seen: HashSet<usize> = todo.iter().copied().collect();
        while let Some(t) = todo.pop() {
            let ty = self.types.get(t)?;
            out.push(t);
            if ty.kind == Kind::Body {
                return None;
            }
            let mut next: Vec<usize> = ty.outer.into_iter().collect();
            for up in ty.superclass.iter().chain(&ty.interfaces) {
                let up = up.as_ref()?;
                if PLAIN.iter().any(|(p, name)| self.is_jdk(up, p, name)) {
                    continue;
                }
                next.push(self.lookup(up).filter(|_| !self.may_be_opaque(up.text))?);
            }
            todo.extend(next.into_iter().filter(|t| seen.insert(*t)));
        }
        Some(out)
    }

    /// Add what `tree`, the version's text `src` of `file`, declares and
    /// switches on.
    fn read(&mut self, file: usize, tree: &Tree, src: &'a str) -> Option<Names<'a>> {
        if tree.root_node().has_error() {
            return None;
        }
        let mut bound = Names::default();
        let mut callables = Callables::default();
        let mut found: Vec<(Switch<'a>, On<'a>)> = Vec::new();
        // The types around the current node, innermost last: end byte, index.
        let mut around: Vec<(usize, usize)> = Vec::new();
        walk_with_parents(tree, |node, parents| {
            while around.last().is_some_and(|a| node.start_byte() >= a.0) {
                around.pop();
            }
            let within = around.last().map(|a| a.1);
            let place = Place { src, file, within };
            let parent = parents.last().copied();
            if let Some(mut ty) = declared(node, parent, &place) {
                let outer = within.and_then(|t| self.types.get(t));
                ty.named = ty.top_level
                    || (ty.kind != Kind::Body
                        && outer.is_some_and(|o| o.named)
                        && parent.is_some_and(|p| is_type_body(p.kind())));
                around.push((node.end_byte(), self.types.len()));
                self.types.push(ty);
                return;
            }
            match node.kind() {
                "package_declaration" => bound.package = path(node).and_then(|n| text(n, src)),
                "import_declaration" => import(node, src, &mut bound),
                "type_parameter" => bound.type_params.extend(
                    children(node)
                        .into_iter()
                        .find(|c| c.kind() == "type_identifier")
                        .and_then(|n| text(n, src)),
                ),
                "field_declaration" => {
                    if let Some(ty) = within.and_then(|t| self.types.get_mut(t)) {
                        for d in children(node) {
                            if let Some(name) = declared_name(d, "variable_declarator", src) {
                                ty.fields.insert(name, place.variable(node, d));
                            }
                        }
                    }
                }
                // Only their names count: they hide a type.
                "constant_declaration" => {
                    if let Some(ty) = within.and_then(|t| self.types.get_mut(t)) {
                        for d in children(node) {
                            if let Some(name) = declared_name(d, "variable_declarator", src) {
                                ty.fields.insert(name, None);
                            }
                        }
                    }
                }
                "method_declaration" => {
                    let name = declared_name(node, "method_declaration", src);
                    let ty = within.and_then(|t| self.types.get_mut(t));
                    if let (Some(name), Some(ty)) = (name, ty) {
                        ty.methods
                            .entry(name)
                            .and_modify(|m| *m = None)
                            .or_insert_with(|| method(node, &place));
                    }
                }
                "enum_constant" => {
                    if let Some(ty) = within.and_then(|t| self.types.get_mut(t)) {
                        let name = declared_name(node, "enum_constant", src);
                        ty.fields.extend(name.map(|name| (name, None)));
                        // One that can't be read must not go unnoticed.
                        ty.constants.insert(name.unwrap_or("?"));
                    }
                }
                "switch_expression" => {
                    let is_named = |t: &usize| self.types.get(*t).is_some_and(|ty| ty.named);
                    if let Some(t) = within.filter(is_named) {
                        found.extend(switch(node, parents, &place, t, &mut callables));
                    }
                }
                _ => {}
            }
        });
        // A field may be declared after the method that uses it.
        for (switch, on) in found {
            let ty = match on {
                On::Typed(ty) => Some(ty),
                On::Field(name) => {
                    let ty = self.types.get(switch.ty);
                    ty.and_then(|ty| ty.fields.get(name).copied().flatten())
                }
                On::Call(call) => {
                    // The method's type may be in a file not read yet.
                    self.calls.push((switch, call));
                    continue;
                }
            };
            self.switches.extend(ty.map(|ty| (switch, ty)));
        }
        Some(bound)
    }
}

/// Where a node is.
struct Place<'a> {
    src: &'a str,
    file: usize,
    within: Option<usize>,
}

impl<'a> Place<'a> {
    /// The type written at `node`: `T`, `a.b.T`, `T<..>` or `a.b.T<..>`.
    fn type_ref(&self, node: Node) -> Option<TypeRef<'a>> {
        let node = match node.kind() {
            "generic_type" => children(node).into_iter().next()?,
            _ => node,
        };
        let text = text(node, self.src)?;
        let plain = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '.');
        let read = matches!(node.kind(), "type_identifier" | "scoped_type_identifier");
        (read && text.chars().all(plain)).then_some(TypeRef {
            text,
            file: self.file,
            at: node.start_byte(),
            within: self.within,
        })
    }

    /// The type written at `node`, if that is only a simple name.
    fn simple_type(&self, node: Node) -> Option<TypeRef<'a>> {
        (node.kind() == "type_identifier").then(|| self.type_ref(node))?
    }

    /// The type of the variable `declarator` of the declaration `node`.
    fn variable(&self, node: Node, declarator: Node) -> Option<TypeRef<'a>> {
        if declarator.child_by_field_name("dimensions").is_some() {
            return None;
        }
        self.type_ref(node.child_by_field_name("type")?)
    }

    /// The types a `superclass` or `type_list` names.
    fn types(&self, list: Node) -> Vec<Option<TypeRef<'a>>> {
        children(list)
            .into_iter()
            .filter(|n| n.is_named())
            .map(|n| self.type_ref(n))
            .collect()
    }
}

/// The type `node` declares, or whose body it is when that has no name.
fn declared<'a>(node: Node, parent: Option<Node>, place: &Place<'a>) -> Option<Type<'a>> {
    let parent = parent?;
    let kind = match node.kind() {
        "enum_declaration" => Kind::Enum,
        // `Sealed` once its `permits` is read.
        "class_declaration"
        | "interface_declaration"
        | "record_declaration"
        | "annotation_type_declaration" => Kind::Other,
        "class_body"
            if matches!(
                parent.kind(),
                "object_creation_expression" | "enum_constant"
            ) =>
        {
            Kind::Body
        }
        _ => return None,
    };
    let mut ty = Type {
        file: place.file,
        name: "",
        kind,
        top_level: parent.kind() == "program",
        named: false,
        scope: 0..0,
        outer: place.within,
        superclass: None,
        interfaces: Vec::new(),
        fields: HashMap::new(),
        methods: HashMap::new(),
        constants: BTreeSet::new(),
        permits: Vec::new(),
        sealed: false,
    };
    if kind == Kind::Body {
        return Some(ty);
    }
    // A name that can't be read must not look like a body without one.
    ty.name = node
        .child_by_field_name("name")
        .and_then(|n| text(n, place.src))
        .unwrap_or("?");
    ty.scope = match parent.kind() {
        "program" | "class_body" | "interface_body" | "annotation_type_body" => parent.byte_range(),
        "enum_body_declarations" => parent.parent().unwrap_or(parent).byte_range(),
        // A local type, from its declaration on.
        _ => node.start_byte()..parent.end_byte(),
    };
    for child in children(node) {
        match child.kind() {
            "superclass" => ty.superclass = Some(place.types(child).pop().flatten()),
            "super_interfaces" | "extends_interfaces" => {
                for list in children(child) {
                    if list.kind() == "type_list" {
                        ty.interfaces.extend(place.types(list));
                    }
                }
            }
            // The components of a record.
            "formal_parameters" => {
                for param in children(child) {
                    let name = match param.kind() {
                        "spread_parameter" => children(param)
                            .into_iter()
                            .find_map(|d| declared_name(d, "variable_declarator", place.src)),
                        _ => declared_name(param, "formal_parameter", place.src),
                    };
                    ty.fields.extend(name.map(|name| (name, None)));
                }
            }
            _ => {}
        }
    }
    ty.sealed = has_modifier(node, "sealed");
    if ty.sealed && node.kind() == "interface_declaration" {
        if let Some(permits) = permitted(node, place) {
            ty.kind = Kind::Sealed;
            ty.constants = permits.iter().map(|p| p.text).collect();
            ty.permits = permits;
        }
    }
    Some(ty)
}

/// The method `node` declares, if it is static, not private and without variable
/// arguments, and its return type is a simple name.
fn method<'a>(node: Node, place: &Place<'a>) -> Option<Method<'a>> {
    if !has_modifier(node, "static")
        || has_modifier(node, "private")
        || node.child_by_field_name("dimensions").is_some()
    {
        return None;
    }
    let mut params = children(node.child_by_field_name("parameters")?);
    params.retain(|n| n.is_named());
    if params.iter().any(|p| p.kind() != "formal_parameter") {
        return None;
    }
    Some(Method {
        returns: place.simple_type(node.child_by_field_name("type")?)?,
        argc: params.len(),
    })
}

/// The types the sealed interface at `node` permits. `None` if it has type
/// parameters or no `permits`, or one of them is not a simple name.
fn permitted<'a>(node: Node, place: &Place<'a>) -> Option<Vec<TypeRef<'a>>> {
    if node.child_by_field_name("type_parameters").is_some() {
        return None;
    }
    let clause = node.child_by_field_name("permits")?;
    let mut lists = children(clause).into_iter();
    let list = lists.find(|c| c.kind() == "type_list")?;
    let types = children(list).into_iter().filter(|n| n.is_named());
    types.map(|n| place.simple_type(n)).collect()
}

fn has_modifier(node: Node, modifier: &str) -> bool {
    children(node)
        .into_iter()
        .filter(|c| c.kind() == "modifiers")
        .any(|m| children(m).iter().any(|c| c.kind() == modifier))
}

fn is_type_body(kind: &str) -> bool {
    matches!(
        kind,
        "class_body" | "interface_body" | "enum_body_declarations" | "annotation_type_body"
    )
}

/// What a `switch` selects on.
enum On<'a> {
    /// A parameter or local of this type.
    Typed(TypeRef<'a>),
    /// The field of the type around it with this name, not looked up yet.
    Field(&'a str),
    /// What this call returns, not looked up yet.
    Call(Call<'a>),
}

/// The selector of a `switch` as written.
enum Selector<'a> {
    /// `k`
    Name(&'a str),
    /// `this.k`
    Own(&'a str),
    /// `F.m(..)`, with this many arguments.
    Call(&'a str, &'a str, usize),
}

/// The `switch` at `node` in the type `t`, if it is in a method or constructor,
/// surely must cover every value, and all its labels can be read.
fn switch<'t, 'a>(
    node: Node<'t>,
    parents: &[Node<'t>],
    place: &Place<'a>,
    t: usize,
    callables: &mut Callables<'t, 'a>,
) -> Option<(Switch<'a>, On<'a>)> {
    // The grammar has one node for statements and expressions. As a statement,
    // only one with patterns must cover every value.
    let is_value = matches!(
        parents.last()?.kind(),
        "return_statement"
            | "yield_statement"
            | "throw_statement"
            | "variable_declarator"
            | "assignment_expression"
            | "argument_list"
            | "parenthesized_expression"
            | "binary_expression"
            | "unary_expression"
            | "ternary_expression"
            | "cast_expression"
            | "lambda_expression"
            | "array_initializer"
    );
    let src = place.src;
    let body = node.child_by_field_name("body")?;
    let Labels {
        covered,
        patterns,
        qualifiers,
    } = labels(body, place, is_value)?;
    let selector = selector(node.child_by_field_name("condition")?, src)?;

    let mut callable = None;
    for &up in parents.iter().rev() {
        match up.kind() {
            "method_declaration" | "constructor_declaration" => {
                callable = Some(up);
                break;
            }
            // An initializer.
            "compact_constructor_declaration" | "static_initializer" => return None,
            kind if is_type_body(kind) || kind == "enum_body" => return None,
            _ => {}
        }
    }
    let callable = callable?;
    let binders = move || {
        let callables = callables;
        callables
            .entry(callable.id())
            .or_insert_with(|| binders(callable, src))
    };
    let on = match selector {
        Selector::Own(name) => On::Field(name),
        Selector::Name(name) => match binders().get(name).map(Vec::as_slice) {
            None => On::Field(name),
            Some([one]) if one.scope.contains(&node.start_byte()) => {
                let (declaration, declarator) = one.typed?;
                On::Typed(place.variable(declaration, declarator)?)
            }
            Some(_) => return None,
        },
        // Java prefers a variable of the name to the type.
        Selector::Call(receiver, method, argc) => {
            (!binders().contains_key(receiver)).then_some(())?;
            On::Call(Call {
                receiver: TypeRef {
                    text: receiver,
                    file: place.file,
                    at: node.start_byte(),
                    within: Some(t),
                },
                method,
                argc,
            })
        }
    };
    let switch = Switch {
        file: place.file,
        ty: t,
        method: text(callable.child_by_field_name("name")?, src)?,
        covered,
        patterns,
        qualifiers,
    };
    Some((switch, on))
}

/// The variable or call in the parentheses `condition`.
fn selector<'a>(condition: Node, src: &'a str) -> Option<Selector<'a>> {
    let parts = children(condition);
    let [_, node, _] = parts.as_slice() else {
        return None;
    };
    match node.kind() {
        "identifier" => Some(Selector::Name(text(*node, src)?)),
        "field_access" if node.child_by_field_name("object")?.kind() == "this" => {
            // `K.this.k` and the like have more parts.
            (children(*node).len() == 3).then_some(())?;
            let field = node.child_by_field_name("field")?;
            Some(Selector::Own(text(field, src)?))
        }
        "method_invocation" => {
            let object = node.child_by_field_name("object")?;
            // `F.<T>m()` and the like have more parts.
            (object.kind() == "identifier" && children(*node).len() == 4).then_some(())?;
            let mut args = children(node.child_by_field_name("arguments")?);
            args.retain(|n| n.is_named());
            let method = node.child_by_field_name("name")?;
            Some(Selector::Call(
                text(object, src)?,
                text(method, src)?,
                args.len(),
            ))
        }
        _ => None,
    }
}

/// What the labels of a `switch` name.
#[derive(Default)]
struct Labels<'a> {
    /// The constants, or the names of the types in the patterns.
    covered: BTreeSet<&'a str>,
    /// The types in the patterns; empty if the labels are constants.
    patterns: Vec<TypeRef<'a>>,
    /// What the constants are qualified with.
    qualifiers: Vec<&'a str>,
}

/// The labels of a `switch` with this `body`: all constants, only if
/// `constants` are of interest, or all type patterns. `None` when it has a
/// label of another form, or none.
fn labels<'a>(body: Node, place: &Place<'a>, constants: bool) -> Option<Labels<'a>> {
    let src = place.src;
    let mut out = Labels::default();
    let mut has_constant = false;
    let arms = children(body).into_iter().flat_map(children);
    for label in arms.filter(|n| n.kind() == "switch_label") {
        let parts = children(label);
        if parts.first()?.kind() != "case" {
            return None; // `default`
        }
        for part in parts.iter().skip(1).filter(|p| p.kind() != ",") {
            let name = match part.kind() {
                "pattern" => {
                    // Not a record pattern.
                    let mut forms = children(*part).into_iter();
                    let pattern = forms.find(|c| c.kind() == "type_pattern")?;
                    let ty = place.simple_type(children(pattern).into_iter().next()?)?;
                    out.patterns.push(ty);
                    out.covered.insert(ty.text);
                    continue;
                }
                _ if !constants => return None,
                "identifier" => *part,
                "field_access" => {
                    let object = part.child_by_field_name("object")?;
                    out.qualifiers.push(text(object, src)?);
                    part.child_by_field_name("field")?
                }
                // Also a guard.
                _ => return None,
            };
            has_constant = true;
            out.covered.insert(text(name, src)?);
        }
    }
    // Exactly one of the two.
    (has_constant == out.patterns.is_empty() && !out.covered.is_empty()).then_some(out)
}

/// The names bound in methods, by the method's node: one with many
/// `switch`es is read once.
type Callables<'t, 'a> = HashMap<usize, HashMap<&'a str, Vec<Binder<'t>>>>;

/// A place that binds a name in a method.
struct Binder<'t> {
    /// The declaration with the type and its declarator; `None` for a form
    /// not followed.
    typed: Option<(Node<'t>, Node<'t>)>,
    scope: Range<usize>,
}

/// Every name bound inside `callable`, with where it is bound.
fn binders<'t, 'a>(callable: Node<'t>, src: &'a str) -> HashMap<&'a str, Vec<Binder<'t>>> {
    let mut out: HashMap<&'a str, Vec<Binder>> = HashMap::new();
    let params = callable.child_by_field_name("parameters");
    let mut todo = vec![callable];
    while let Some(node) = todo.pop() {
        let parts = children(node);
        // The names bound right in `node`, and how to read the type.
        let other = |name: Option<Node<'t>>| {
            let binder = Binder {
                typed: None,
                scope: callable.byte_range(),
            };
            (name, binder)
        };
        let mut found: Vec<(Option<Node<'t>>, Binder)> = Vec::new();
        match node.kind() {
            "formal_parameters" => {
                let own = params == Some(node);
                for p in parts.iter().filter(|p| p.kind() == "formal_parameter") {
                    let binder = Binder {
                        typed: own.then_some((*p, *p)),
                        scope: callable.byte_range(),
                    };
                    found.push((p.child_by_field_name("name"), binder));
                }
            }
            "local_variable_declaration" => {
                // To the end of the block around it, from the end on: an
                // initializer can't use the variable.
                let end = node.parent().map_or(node.end_byte(), |p| p.end_byte());
                for d in parts.iter().filter(|d| d.kind() == "variable_declarator") {
                    let binder = Binder {
                        typed: Some((node, *d)),
                        scope: d.end_byte()..end,
                    };
                    found.push((d.child_by_field_name("name"), binder));
                }
            }
            "enhanced_for_statement" => {
                let binder = Binder {
                    typed: Some((node, node)),
                    scope: node
                        .child_by_field_name("body")
                        .map_or(0..0, |b| b.byte_range()),
                };
                found.push((node.child_by_field_name("name"), binder));
            }
            // Those of a local variable are done above.
            "field_declaration" | "constant_declaration" | "spread_parameter" => {
                for d in parts.iter().filter(|d| d.kind() == "variable_declarator") {
                    found.push(other(d.child_by_field_name("name")));
                }
            }
            "catch_formal_parameter" | "resource" | "instanceof_expression" => {
                found.push(other(node.child_by_field_name("name")));
            }
            "lambda_expression" => {
                let single = node.child_by_field_name("parameters");
                found.push(other(single.filter(|p| p.kind() == "identifier")));
            }
            "inferred_parameters" | "type_pattern" | "record_pattern_component" => {
                let names = parts.iter().filter(|c| c.kind() == "identifier");
                found.extend(names.map(|n| other(Some(*n))));
            }
            _ => {}
        }
        for (name, binder) in found {
            if let Some(name) = name.and_then(|n| text(n, src)) {
                out.entry(name).or_default().push(binder);
            }
        }
        todo.extend(parts);
    }
    out
}

/// Visit every node of `tree` with its parents, the root first. Iterative, as
/// [`super::walk`].
fn walk_with_parents<'t>(tree: &'t Tree, mut visit: impl FnMut(Node<'t>, &[Node<'t>])) {
    let mut cursor = tree.walk();
    let mut parents = Vec::new();
    loop {
        let node = cursor.node();
        visit(node, &parents);
        if cursor.goto_first_child() {
            parents.push(node);
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return;
            }
            parents.pop();
        }
    }
}

/// The source tree of the file at `path`: its directory without those of its
/// package, or the whole directory when that doesn't end in them.
fn source_root<'a>(path: &'a str, package: Option<&str>) -> &'a str {
    let dir = path.rsplit_once('/').map_or("", |(dir, _)| dir);
    let Some(package) = package.map(|p| p.replace('.', "/")) else {
        return dir;
    };
    match dir.strip_suffix(package.as_str()) {
        Some("") => "",
        // `ap` does not end in the directory `p`.
        Some(root) => root.strip_suffix('/').unwrap_or(dir),
        None => dir,
    }
}

/// Whether code in the source tree `from` surely sees the types of the tree
/// `to`: the same tree, or the main tree of the module `from` tests.
fn sees(from: &str, to: &str) -> bool {
    let tests = || {
        let module = to.strip_suffix("src/main/java")?;
        let set = from
            .strip_prefix(module)?
            .strip_prefix("src/")?
            .strip_suffix("/java")?;
        let is_test = set == "test" || (set.ends_with("Test") && !set.contains('/'));
        Some(is_test && (module.is_empty() || module.ends_with('/')))
    };
    from == to || tests() == Some(true)
}

/// Add the name an import binds and its path, or the package of `a.*`.
fn import<'a>(node: Node, src: &'a str, names: &mut Names<'a>) {
    let Some(path) = path(node) else {
        return;
    };
    let Some(full) = text(path, src) else {
        return;
    };
    let parts = children(node);
    let is_static = parts.iter().any(|c| c.kind() == "static");
    if parts.iter().any(|c| c.kind() == "asterisk") {
        names.globs.push(full);
        names.static_glob |= is_static;
        return;
    }
    let name = text(path.child_by_field_name("name").unwrap_or(path), src);
    names.imports.extend(name.map(|n| (n, full)));
    names.static_names.extend(name.filter(|_| is_static));
}

/// The name in a `package` or `import` declaration.
fn path(node: Node) -> Option<Node> {
    children(node)
        .into_iter()
        .find(|c| matches!(c.kind(), "identifier" | "scoped_identifier"))
}

/// The name `node` declares if it is of this kind.
fn declared_name<'a>(node: Node, kind: &str, src: &'a str) -> Option<&'a str> {
    (node.kind() == kind).then_some(())?;
    text(node.child_by_field_name("name")?, src)
}

/// The children of `n` without comments, anonymous nodes included.
fn children(n: Node) -> Vec<Node> {
    let mut c = n.walk();
    n.children(&mut c).filter(|n| !n.is_extra()).collect()
}

fn text<'a>(n: Node, src: &'a str) -> Option<&'a str> {
    src.get(n.byte_range())
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    #[test]
    fn tokens_skip_comments_and_literals() {
        for (text, want) in [
            ("case A->1;", "case A - > 1 ;"),
            ("a // b {\nc /* d } */ e", "a c e"),
            (r#"a "b { \" c" d '"' e '\'' f '\\' g"#, "a d e f g"),
            ("a \"\"\"\n b \" { \\\"\"\" c\n\"\"\" d", "a d"),
            ("a \"b {\nc 'd\ne", "a c e"),
            ("a /* b", "a"),
            ("a /*/ b", "a"),
            ("a // b", "a"),
            ("a \"\"\" b \" c", "a"),
            ("é.ñ$_1 → \"日本\" '語' ü", "é . ñ$_1 → ü"),
            ("\"", ""),
            ("'\\", ""),
            ("", ""),
        ] {
            assert_eq!(tokens(text).join(" "), want, "{text:?}");
        }
    }

    #[test]
    fn enum_words_are_the_constants() {
        for (text, want) in [
            ("enum K { A, B }", "K: A B"),
            (
                "enum K implements I<X>, J { A(1, x), B { int f; }, C(new int[]{y}); int z; }",
                "K: A B C",
            ),
            (
                "enum K { @Deprecated A, @a.b.N(\"x\") B, /* C, */ D // E\n }",
                "K: A B D",
            ),
            ("enum K { A; enum L { B } }", "K: A; L: B"),
            ("enum É { Ä, Ö }", "É: Ä Ö"),
            ("enum K { A, B", "K: A B"),
            ("enum K { A(1, B", "K: A"),
            ("enum K { \"A, B }", "K: "),
            ("enum K } A {", "K: "),
            ("enum K", "K: "),
            ("enum {", ""),
            ("enum", ""),
            ("class enumK { A }", ""),
        ] {
            let found: Vec<String> = enum_words(&tokens(text))
                .into_iter()
                .map(|(name, words)| {
                    let words: Vec<&str> = words.into_iter().collect();
                    format!("{name}: {}", words.join(" "))
                })
                .collect();
            assert_eq!(found.join("; "), want, "{text:?}");
        }
    }

    #[test]
    fn permitted_words_are_the_names_in_permits() {
        for (text, want) in [
            ("sealed interface I permits A, B { C d(); }", "I: A B"),
            (
                "sealed interface I<T> extends J<T>, K permits p.A {}",
                "I: A p",
            ),
            (
                "sealed interface I /* x */ permits A, // B\n C {}",
                "I: A C",
            ),
            (
                "interface I permits A { interface J permits B {} }",
                "I: A; J: B",
            ),
            ("interface I { int permits = A; }", ""),
            ("sealed class C permits A {}", ""),
            ("interface I permits A, B", "I: A B"),
            ("interface I permits", "I: "),
            ("interface I", ""),
            ("@interface {", ""),
            ("interface", ""),
        ] {
            let found: Vec<String> = permitted_words(&tokens(text))
                .into_iter()
                .map(|(name, words)| {
                    let words: Vec<&str> = words.into_iter().collect();
                    format!("{name}: {}", words.join(" "))
                })
                .collect();
            assert_eq!(found.join("; "), want, "{text:?}");
        }
    }

    #[test]
    fn a_new_switch_is_seen_in_the_text() {
        let old = "int f() { return switch (k) { case A -> { yield 1; } }; }";
        for (name, new, want) in [
            ("the same", old.to_string(), false),
            ("other code", format!("{old} int g() {{ }}"), false),
            ("layout", old.replace("{ yield", "{ // }\n yield"), false),
            ("an arm", old.replace("yield 1", "yield 2"), true),
            ("a copy", format!("{old} {old}"), true),
            ("the token before", old.replace("return", "x ="), true),
            (
                "another one",
                format!("{old} {}", old.replace('A', "B")),
                true,
            ),
            (
                "never closed",
                "return switch (k) { case A".to_string(),
                true,
            ),
            ("at the start", "switch".to_string(), true),
        ] {
            assert_eq!(has_new_switch(old, &new), want, "{name}");
        }
    }

    /// The findings, and whether a dropped tree was parsed again.
    fn cost(files: &[[&str; 4]]) -> (usize, bool) {
        let files: Vec<FileAnalysis> = files
            .iter()
            .zip(["K.java", "U.java"])
            .map(|(&[base, ours, theirs, merged], path)| {
                let f = FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged,
                };
                analyze_file(&f, false).unwrap()
            })
            .collect();
        let mut out = Vec::new();
        let peak = reparsed::peak_of(|| run(&files, &[], None, &mut out));
        (out.len(), peak > 0)
    }

    #[test]
    fn trees_are_read_only_after_an_enum_and_a_switch_changed() {
        const K: &str = "enum K {\n    A;\n    int f() { return 1; }\n}\n";
        const C: &str = "enum K {\n    A, C;\n    int f() { return 1; }\n}\n";
        const BODY: &str =
            "enum K {\n    A;\n    int f() { return g(2); }\n    int g(int n) { return n; }\n}\n";
        const U: &str = "class U {\n}\n";
        const S: &str =
            "class U {\n    int g(K k) {\n        return switch (k) { case A -> 1; };\n    }\n}\n";
        const S2: &str = "class U {\n    int g(K k) {\n        return switch (k) { case A -> 1; };\n    }\n    int h;\n}\n";
        const OTHER: &str =
            "class U {\n    int g(J j) {\n        return switch (j) { case A -> 1; };\n    }\n}\n";
        let k = [K, C, K, C];
        let u = [U, U, S, S];
        assert_eq!(cost(&[k, u]), (1, true));
        for (name, files) in [
            ("a method of the enum", [[K, BODY, K, BODY], u]),
            ("only a constant", [k, [U; 4]]),
            ("only a constant, by a switch", [k, [S; 4]]),
            ("only a switch", [[K; 4], u]),
            ("a switch on the same side", [k, [U, S, U, S]]),
            ("a constant on both sides", [[K, C, C, C], u]),
            ("a new enum", [["", C, "", C], u]),
            ("another part of the file", [k, [S, S, S2, S2]]),
            ("a switch without the name", [k, [U, U, OTHER, OTHER]]),
        ] {
            assert_eq!(cost(&files), (0, false), "{name}");
        }
        // The file with the `switch` need not name the enum.
        let get = |text: &str| text.replace("}\n}", "}\n    static K get() { return A; }\n}");
        let [with, grown] = [K, C].map(get);
        let call = |on: &str| {
            format!("class U {{\n    int g() {{\n        return switch ({on}.get()) {{ case A -> 1; }};\n    }}\n}}\n")
        };
        let used = call("K");
        let get = [&*with, &*grown, &*with, &*grown];
        assert_eq!(cost(&[get, [U, U, &used, &used]]), (1, true));
        let used = call("J");
        assert_eq!(cost(&[k, [U, U, &used, &used]]), (0, false));
    }

    #[test]
    fn the_method_of_a_switch_is_seen_in_the_text() {
        for (text, want) in [
            ("switch (F.get()) {", "get"),
            ("switch /* a */ (F . get (1", "get"),
            (
                "switch (F.a()) { } switch (k) { } switch (F.b()) { }",
                "a b",
            ),
            ("switch (get()) {", ""),
            ("switch (p.F.get()) {", ""),
            ("switch (F.k) {", ""),
            ("switch (F.", ""),
        ] {
            assert_eq!(switched_calls(text).join(" "), want, "{text:?}");
        }
        for (text, want) in [
            ("enum K { A; static K get() { } }", true),
            ("K /* a */ get(", true),
            ("K get;", false),
            ("K[] get()", false),
            ("KK get()", false),
            ("K other() { get(); }", false),
            ("K get", false),
        ] {
            assert_eq!(returns(text, "K", &["get"].into()), want, "{text:?}");
            assert!(!returns(text, "K", &HashSet::new()), "{text:?}");
        }
    }

    #[test]
    fn trees_are_read_only_after_a_permits_and_a_switch_changed() {
        const I: &str =
            "sealed interface I permits A {\n}\nfinal class A implements I {\n}\nfinal class B {\n}\n";
        const BODY: &str = "sealed interface I permits A {\n    int B = 1;\n}\nfinal class A implements I {\n}\nfinal class B {\n}\n";
        const GROWN: &str = "sealed interface I permits A, B {\n}\nfinal class A implements I {\n}\nfinal class B implements I {\n}\n";
        const U: &str = "class U {\n}\n";
        const S: &str =
            "class U {\n    int g(I i) {\n        return switch (i) { case A a -> 1; };\n    }\n}\n";
        let i = [I, GROWN, I, GROWN];
        let u = [U, U, S, S];
        assert_eq!(cost(&[i, u]), (1, true));
        for (name, files) in [
            ("only the permits", [i, [U; 4]]),
            ("only the permits, by a switch", [i, [S; 4]]),
            ("the interface's body", [[I, BODY, I, BODY], u]),
        ] {
            assert_eq!(cost(&files), (0, false), "{name}");
        }
    }
}
