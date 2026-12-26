//! Part of check 1, [`FindingKind::BrokenReference`]: one side makes a Rust
//! function, method, associated function, associated constant or struct field
//! private (`pub fn load()` to `fn load()`, `pub const N: u8` to `const N: u8`,
//! `pub x: i32` to `x: i32`, `K(pub i32)` to `K(i32)`), the other adds a use of
//! it from outside its module. Git merges this cleanly, but the result does not
//! compile (`E0603`, `E0624`, `E0616`, `E0451`, or `E0423` and `E0532` for a
//! tuple struct's constructor).
//!
//! # What counts
//!
//! A function of a module, a field of a module's struct (by its name, or by its
//! number for the first twelve of a tuple struct), a tuple struct's
//! constructor, or a function or constant of a struct or enum without type
//! parameters, in an `impl` next to that type (a method with a plain `self`,
//! `&self` or `&mut self`, or an associated function without a `self`), is
//! followed when every version of the merge declares it once, in the same file,
//! one side made it private to its module, the other side did not touch who
//! sees it, and the merge kept it private. No `pub` is written on a
//! constructor: it is seen where the struct and all of its fields are, so one
//! field made private makes it private too, unless another one was before. A
//! use is *out of reach* when it sits in the same crate, outside that module,
//! but where base let it see the item. A file is reported when the other side
//! added such a use to it and the merged text has one. The narrowing side must
//! have none at all: otherwise it was broken before the merge, or misread here.
//!
//! - A function is used by an import of it, or by a path to it in code. A bare
//!   `load()` doesn't count: the import that binds it does.
//! - A field is used by a struct literal or pattern that names it, and by `p.x`
//!   or `p.0` when `p` is a parameter or `let` with a written type, and nothing
//!   else in the function binds `p`.
//! - A constructor is used by a call of it (`K(1)`, `a::K::<u8>(1)`) and by a
//!   pattern (`K(x)`).
//! - A method is used by a call `k.load()`, when `k` is such a local and its
//!   type is the struct or enum or a reference to it.
//! - An associated function is used by a path to it in code (`K::make()`,
//!   `map(a::K::make)`).
//! - An associated constant is used by a path to it in code, a pattern or an
//!   array's length (`K::N`). It is seen no further than its type is. Its
//!   message has the line of the first such use.
//!
//! Paths are followed through a file's own modules, or through the one `use`
//! that binds their first name.
//!
//! # What is left out
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out: an item under `#[cfg]` or declared twice, a tuple struct with a field
//! under `#[cfg]` (the numbers of the others and the constructor depend on it),
//! any `#[path]` or `include!` in the merge, a parent module that two files or
//! an import may hold, a function whose module may offer something else of that
//! name, and a struct or enum that may have a `Deref` (`p.x` may then be a
//! field of its target), except for a constructor, which no `Deref` provides.
//! An import of a struct whose constructor is private binds the type alone, so
//! a bare `K(1)` may then be something else: it is left out in a file with a
//! glob import, or with a function, constant, static or local of that name
//! anywhere, and so are the prelude's `Some`, `Ok` and `Err`. A function with
//! the name of a variant of its enum is left out too: `K::make` is the variant.
//! The compiler skips a private method for one a trait provides, so a method or
//! associated function is left out when a trait in the merge has a function of
//! its name, when its type implements or derives a trait that is not a
//! well-known one, when an attribute or macro may add to either, and when std's
//! traits have the name (`clone`, `next`; `default` or `from` without a
//! `self`). An associated function is also left out when a second `impl` of a
//! type of that name has one of its name. All that holds for an associated
//! function also holds for a constant, and a trait's constant counts like its
//! function. A trait in a file outside the merge can only step in where it is
//! in scope, so such a use is also left out in a file with a glob import, or
//! with an import not known to be something else than a trait: an item or
//! module of the merge's files, or a well-known part of std. `crate::` leads
//! nowhere in a file without a path or outside `src` (or under `src/bin`): the
//! file may be any module of its crate. An item of `lib.rs` or `main.rs`, which
//! are roots of two crates, only counts in that file itself.
//!
//! Known misses: a visibility narrowed to `pub(super)`, `pub(self)` or the
//! like; a tuple struct's fields past the twelfth, also when only one of those
//! made the constructor private, and a pattern that numbers its fields
//! (`K { 0: x }`); a constructor as a bare value (`map(K)`) or as `Self(1)`; unions;
//! functions and constants of a generic struct or enum, in an `impl` outside
//! the type's module or with a typed `self` (`self: Rc<Self>`); a method named
//! by its path (`K::load(&k)`), and an associated function or constant named by
//! `Self::make()` or `<K>::make()`; a
//! constant of a module; a use in a macro's arguments (`assert_eq!(K::N, 1)`),
//! through a glob import or from another crate (a file in `tests/`); and a
//! field or method of anything but a plainly typed local (`a.b.x`, `Box<P>`, an
//! inferred `let`).
//!
//! Known false alarms: a bare `K(1)` when a macro called inside that function
//! defines a function `K`. The others all come from a file that is not part of
//! the merge: a `Deref` for the type there, and an `impl` for it there of a
//! trait that a macro brings into scope, or of `Iterator` when the private
//! method has the name of one that trait has by default (`count`).
//!
//! # Cost
//!
//! One text scan of each version of a changed file. Only when that finds a
//! `pub` that may have been dropped (for a constant only in a file that has an
//! `impl` in base): one walk of each version of that file. The scan reads the
//! fields of tuple structs in the other versions only when base has a `pub`
//! one. Only when an item was made private: one walk of every merged file, and
//! then, only if one has a use out of reach, of the other versions that have
//! the item's name.

use super::imports::any_binder;
use super::paths_rust::{children, may_define, name, scope, segments, text, RustFile};
use super::{
    mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use tree_sitter::Node;

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let rust = || files.iter().filter(|f| f.lang.name() == "rust");
    let candidates: Vec<HashSet<Declared>> = rust()
        .map(|f| {
            let mut found = candidates(f.src);
            narrowed_constants(f.src, &mut found);
            found
        })
        .collect();
    if candidates.iter().all(HashSet::is_empty) {
        return;
    }
    // `None`: a file can't be parsed (again), so its uses are unknown.
    let files: Option<Vec<RustFile>> = rust().map(RustFile::new).collect();
    if let Some(found) = files.and_then(|files| findings(&files, &candidates, opaque)) {
        out.extend(found);
    }
}

fn findings(
    files: &[RustFile],
    candidates: &[HashSet<Declared>],
    opaque: &[&str],
) -> Option<Vec<Finding>> {
    let moved = files.iter().flat_map(|f| f.src).any(moves_modules);
    if moved || opaque.iter().any(|s| moves_modules(s)) {
        return Some(Vec::new());
    }
    let places: Vec<Place> = files
        .iter()
        .map(|f| place(f.path.unwrap_or_default()))
        .collect();
    let mut targets = made_private(files, &places, candidates)?;
    targets.retain(|t| !t.may_be_another(files, opaque));
    if targets.is_empty() {
        return Some(Vec::new());
    }
    let wanted: HashSet<Declared> = targets.iter().map(Target::declared).collect();

    let merged = Version::new(files, &places, MERGED, &wanted)?;
    targets.retain(|t| {
        (0..files.len()).any(|file| merged.out_of_reach(t, file) > 0) && !merged.unclear(t)
    });
    if targets.is_empty() {
        return Some(Vec::new());
    }
    let base = Version::new(files, &places, BASE, &wanted)?;
    let ours = Version::new(files, &places, OURS, &wanted)?;
    let theirs = Version::new(files, &places, THEIRS, &wanted)?;

    let mut out = Vec::new();
    for t in &targets {
        let (side, other) = match t.side {
            MergeSide::Ours => (&ours, &theirs),
            MergeSide::Theirs => (&theirs, &ours),
        };
        if (0..files.len()).any(|file| side.out_of_reach(t, file) > 0) {
            continue; // Broken before the merge.
        }
        for (file, f) in files.iter().enumerate() {
            if merged.out_of_reach(t, file) > 0
                && other.out_of_reach(t, file) > base.out_of_reach(t, file)
                && !(t.method_owner().is_some() && merged.may_import_trait(file))
            {
                let line = merged.lines_out_of_reach(t, file).into_iter().min();
                out.push(Finding {
                    path: f.path.map(str::to_string),
                    kind: FindingKind::BrokenReference,
                    symbol: t.symbol().to_string(),
                    side: Some(t.side),
                    message: t.message(files, &places, line),
                });
            }
        }
    }
    Some(out)
}

/// Whether a module may not be where its file's path says, or hold more than
/// its file shows.
fn moves_modules(src: &str) -> bool {
    src.contains("#[path")
        || (src.contains("cfg_attr") && src.contains("path ="))
        || src.contains("include!")
}

// ---------------------------------------------------------------- Text scan

/// A function, method or associated constant (`true`) or field (`false`) by its
/// name, without `r#`.
/// A tuple struct's field has one of [`INDICES`] as its name, its constructor
/// has [`CONSTRUCTOR`].
type Declared<'a> = (bool, &'a str);

/// The names of the tuple fields this check follows.
const INDICES: [&str; 12] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11"];

/// The name of a tuple struct's constructor in a [`Declared`]. No field has it,
/// and every text that uses a constructor holds it.
const CONSTRUCTOR: &str = "(";

/// What one side may have made private in a file, by its text alone: one of its
/// `pub`s is gone there and in the merged text, but the item is not.
fn candidates(src: [&str; 4]) -> HashSet<Declared<'_>> {
    let [base, ours, theirs, merged] = src;
    let mut out = HashSet::new();
    if merged == base || (ours == base && theirs == base) {
        return out;
    }
    let changed = [ours, theirs].into_iter().filter(|s| *s != base);
    narrowed_tuple_fields(base, changed.clone(), merged, &mut out);
    let before = published(base);
    if before.is_empty() {
        return out;
    }
    let after = published(merged);
    let count = |of: &HashMap<Declared, usize>, d: &Declared| of.get(d).copied().unwrap_or(0);
    for side in changed {
        let there = published(side);
        out.extend(before.iter().filter_map(|(&d, &n)| {
            let dropped = count(&there, &d) < n && count(&after, &d) < n;
            (dropped && declares(side, d) && declares(merged, d)).then_some(d)
        }));
    }
    out
}

/// The part of [`candidates`] for tuple fields: those with fewer `pub`s in one
/// of the `sides` and in the merged text, but still there in both.
fn narrowed_tuple_fields<'a>(
    base: &str,
    sides: impl Iterator<Item = &'a str>,
    merged: &str,
    out: &mut HashSet<Declared>,
) {
    let mut before = tuple_fields(base);
    before.retain(|_, (public, _)| *public > 0);
    if before.is_empty() {
        return;
    }
    let after = tuple_fields(merged);
    for side in sides {
        let there = tuple_fields(side);
        for (field, (public, _)) in &before {
            let dropped = |of: &TupleFields| of.get(field).is_some_and(|(n, _)| n < public);
            if dropped(&there) && dropped(&after) {
                out.extend(INDICES.get(field.1).map(|i| (false, *i)));
            }
        }
    }
}

/// By struct and index: how many tuple fields a text declares with a `pub`, of
/// any reach, and how many in all (never 0).
type TupleFields<'a> = HashMap<(&'a str, usize), (usize, usize)>;

fn tuple_fields(src: &str) -> TupleFields<'_> {
    const STRUCT: &str = "struct";
    let mut found = TupleFields::new();
    let mut rest = src;
    let mut before = None;
    while let Some((skipped, after)) = rest.split_once(STRUCT) {
        let glued = skipped.chars().next_back().or(before).is_some_and(is_word);
        rest = after;
        before = STRUCT.chars().next_back();
        if glued || after.starts_with(is_word) {
            continue;
        }
        let Some((name, body)) = word(after) else {
            continue;
        };
        let (fields, end) = tuple_body(body);
        // On from where that stopped, so that no text is read twice.
        rest = body.get(end..).unwrap_or_default();
        before = body.get(..end).unwrap_or(name).chars().next_back();
        for (i, public) in fields.into_iter().take(INDICES.len()).enumerate() {
            let (publics, all) = found.entry((name, i)).or_default();
            *publics += usize::from(public);
            *all += 1;
        }
    }
    found
}

/// Whether each field of a tuple struct has a `pub`, and where its list ends in
/// `text`, which follows the struct's name. No fields for any other struct, or
/// one this can't read.
fn tuple_body(text: &str) -> (Vec<bool>, usize) {
    let bytes = text.as_bytes();
    let mut fields = Vec::new();
    // The brackets open around `i`, and how many of them are square.
    let (mut depth, mut square) = (0_usize, 0_usize);
    // In the field list, not in the type parameters; before a field's first token.
    let (mut listed, mut fresh) = (false, false);
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let rest = text.get(i..).unwrap_or_default();
        if let Some(len) = comment_or_string(rest) {
            i += len;
            continue;
        }
        if fresh && b == b'#' {
            i += attribute_len(rest);
            continue;
        }
        if fresh && !matches!(b, b')' | b',') {
            fields.push(!rest.starts_with("r#") && word(rest).is_some_and(|w| w.0 == "pub"));
            fresh = false;
        }
        match b {
            b'(' | b'<' | b'[' => {
                if depth == 0 && b == b'(' {
                    (listed, fresh) = (true, true);
                }
                depth += 1;
                square += usize::from(b == b'[');
            }
            // The arrow of `fn() -> T`.
            b'>' if i > 0 && bytes.get(i - 1) == Some(&b'-') => {}
            b')' | b'>' | b']' if depth > 0 => {
                depth -= 1;
                square = square.saturating_sub(usize::from(b == b']'));
                if listed && depth == 0 {
                    return (fields, i + 1);
                }
            }
            b'{' | b'}' => break,
            b';' if square == 0 => break,
            _ if depth == 0 => break,
            b',' if listed && depth == 1 => fresh = true,
            _ => {
                // A whole word, or one character that is none.
                let len = rest.find(|c| !is_word(c)).unwrap_or(rest.len());
                i += len.max(rest.chars().next().map_or(1, char::len_utf8));
                continue;
            }
        }
        i += 1;
    }
    (Vec::new(), i.min(text.len()))
}

/// The length of the comment or string `text` starts with.
fn comment_or_string(text: &str) -> Option<usize> {
    let up_to = |end: &str| text.get(2..)?.find(end).map(|i| 2 + i + end.len());
    if text.starts_with("//") {
        return Some(up_to("\n").unwrap_or(text.len()));
    }
    if text.starts_with("/*") {
        return Some(up_to("*/").unwrap_or(text.len()));
    }
    let mut escaped = false;
    let end = text.strip_prefix('"')?.find(|c| {
        let ends = c == '"' && !escaped;
        escaped = c == '\\' && !escaped;
        ends
    });
    Some(end.map_or(text.len(), |i| i + 2))
}

/// The length of the attribute `text` starts with; at least 1.
fn attribute_len(text: &str) -> usize {
    let mut depth = 0_usize;
    let mut i = 1;
    while let Some(b) = text.as_bytes().get(i) {
        // `None` too when `i` is inside a character.
        if let Some(len) = text.get(i..).and_then(comment_or_string) {
            i += len;
            continue;
        }
        i += 1;
        match b {
            b'[' => depth += 1,
            b']' if depth > 1 => depth -= 1,
            b']' => return i,
            _ => {}
        }
    }
    i
}

/// [`candidates`] for the constants of an `impl`: adds the name of each `const`
/// with fewer `pub`s in one side and in the merged text, but still there in both.
/// One of a module is only told apart in the tree.
fn narrowed_constants<'a>(src: [&'a str; 4], out: &mut HashSet<Declared<'a>>) {
    let [base, ours, theirs, merged] = src;
    if merged == base || (ours == base && theirs == base) || !base.contains("impl") {
        return;
    }
    let before = published_constants(base);
    if before.is_empty() {
        return;
    }
    let after = published_constants(merged);
    for side in [ours, theirs].into_iter().filter(|s| *s != base) {
        let there = published_constants(side);
        for (&name, &n) in &before {
            let dropped = |of: &HashMap<&str, usize>| of.get(name).map_or(true, |m| *m < n);
            if dropped(&there)
                && dropped(&after)
                && declares_constant(side, name)
                && declares_constant(merged, name)
            {
                out.insert((true, name));
            }
        }
    }
}

/// How often `src` declares a constant of each name with a `pub`, of any reach.
fn published_constants(src: &str) -> HashMap<&str, usize> {
    let mut found = HashMap::new();
    for text in after_each(src, "pub") {
        let constant = after_limit(text)
            .and_then(word)
            .filter(|(keyword, _)| *keyword == "const")
            .and_then(|(_, rest)| constant_name(rest));
        if let Some(name) = constant {
            *found.entry(name).or_default() += 1;
        }
    }
    found
}

/// Whether `src` may declare the constant `name`, with or without a `pub`.
fn declares_constant(src: &str, name: &str) -> bool {
    after_each(src, "const").any(|text| constant_name(text) == Some(name))
}

/// The constant that `text`, which follows a `const`, declares; none for a
/// `const fn`.
fn constant_name(text: &str) -> Option<&str> {
    let (name, after) = word(text)?;
    is_field_colon(after).then_some(name)
}

/// What follows each `keyword` of `src` that is a whole word.
fn after_each<'a>(src: &'a str, keyword: &'static str) -> impl Iterator<Item = &'a str> {
    src.match_indices(keyword).filter_map(move |(i, _)| {
        let before = src.get(..i)?.chars().next_back();
        let after = src.get(i + keyword.len()..)?;
        (!before.is_some_and(is_word) && !after.starts_with(is_word)).then_some(after)
    })
}

/// How often `src` declares each function and field with a `pub`, of any reach.
fn published(src: &str) -> HashMap<Declared<'_>, usize> {
    let mut found = HashMap::new();
    for declared in after_each(src, "pub").filter_map(declared) {
        *found.entry(declared).or_default() += 1;
    }
    found
}

/// `text`, which follows a `pub`, without the `(crate)` or the like it may start
/// with.
fn after_limit(text: &str) -> Option<&str> {
    let text = text.trim_start();
    match text.strip_prefix('(') {
        Some(limited) => Some(limited.split_once(')')?.1),
        None => Some(text),
    }
}

/// The function or field that `text`, which follows a `pub`, declares.
fn declared(text: &str) -> Option<Declared<'_>> {
    let (first, after) = word(after_limit(text)?)?;
    if is_field_colon(after) {
        return Some((false, first));
    }
    let (mut keyword, mut rest) = (first, after);
    while matches!(keyword, "const" | "async" | "unsafe" | "safe" | "extern") {
        if let Some(abi) = rest.trim_start().strip_prefix('"') {
            rest = abi.split_once('"')?.1;
        }
        (keyword, rest) = word(rest)?;
    }
    if keyword != "fn" {
        return None;
    }
    Some((true, word(rest)?.0))
}

/// The word `text` starts with, without `r#`, and what follows it.
fn word(text: &str) -> Option<(&str, &str)> {
    let text = text.trim_start();
    let text = text.strip_prefix("r#").unwrap_or(text);
    let end = text.find(|c| !is_word(c)).unwrap_or(text.len());
    (end > 0).then(|| text.split_at_checked(end)).flatten()
}

fn is_word(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

/// Whether what follows a name makes it a field's (`x: T`, not `x::T`).
fn is_field_colon(after: &str) -> bool {
    let after = after.trim_start();
    after.starts_with(':') && !after.starts_with("::")
}

/// Whether `src` may declare the item, with or without a `pub`.
fn declares(src: &str, (is_fn, name): Declared) -> bool {
    src.match_indices(name).any(|(i, _)| {
        let (Some(before), Some(after)) = (src.get(..i), src.get(i + name.len()..)) else {
            return false;
        };
        let before = before.strip_suffix("r#").unwrap_or(before);
        if before.ends_with(is_word) || after.starts_with(is_word) {
            return false;
        }
        if is_fn {
            before.trim_end().ends_with("fn")
        } else {
            is_field_colon(after)
        }
    })
}

// ---------------------------------------------------------------- Modules

/// Where a file sits in its crate, as [`RustFile`] has it.
struct Place<'a> {
    /// The path up to `src`, or the file itself when it is a crate root of
    /// its own (`tests/x.rs`, `src/bin/x.rs`); empty without a path.
    krate: String,
    /// The module path in that crate (`src/a/b.rs` -> `[a, b]`).
    module: Vec<&'a str>,
    /// The file may be any module of its crate, so `crate::` leads nowhere.
    unrooted: bool,
}

/// The crate and module path of the file at `path`.
fn place(path: &str) -> Place<'_> {
    let own_crate = || Place {
        krate: path.to_string(),
        module: Vec::new(),
        unrooted: true,
    };
    let comps: Vec<&str> = path
        .split(['/', '\\'])
        .filter(|c| !c.is_empty() && *c != ".")
        .collect();
    let Some(i) = comps.iter().rposition(|c| *c == "src") else {
        return own_crate();
    };
    let (krate, module) = comps.split_at(i + 1);
    let mut module = module.to_vec();
    if module.is_empty() || (module.len() > 1 && module.first() == Some(&"bin")) {
        return own_crate();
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
    Place {
        krate: krate.join("/"),
        module,
        unrooted: false,
    }
}

/// What a member of a struct or enum is, by how it is used.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// `k.x`, `k.0`, `K { x }`.
    Field,
    /// `K(1)`, also as a pattern.
    Constructor,
    /// `k.load()`.
    Method,
    /// `K::make`, `K::N`: a function without a `self`, or a constant.
    Associated,
}

/// A function, method, associated constant, field or constructor that one side
/// made private to its module.
struct Target<'a> {
    /// A function, method or associated constant, not a field or constructor.
    is_fn: bool,
    /// Has a `self`.
    takes_self: bool,
    /// An associated constant: `is_fn` too, as paths name it like a function
    /// without a `self`, and a trait can provide it in the same way.
    is_const: bool,
    name: &'a str,
    /// The struct or enum of a member; `None` for a function.
    owner: Option<&'a str>,
    /// The file that declares it, and the inline modules around it there.
    file: usize,
    scope: Vec<&'a str>,
    /// The full path of its module; never empty.
    parent: Vec<&'a str>,
    /// The module that could see it in base, with everything below.
    reach: Vec<&'a str>,
    side: MergeSide,
}

impl<'a> Target<'a> {
    fn declared(&self) -> Declared<'a> {
        (self.is_fn, self.name)
    }

    fn is_constructor(&self) -> bool {
        !self.is_fn && self.name == CONSTRUCTOR
    }

    /// The name a reader knows it by.
    fn symbol(&self) -> &'a str {
        match self.owner {
            Some(owner) if self.is_constructor() => owner,
            _ => self.name,
        }
    }

    /// How a use names it, if it is a member.
    fn member(&self) -> Option<(Kind, &'a str)> {
        self.owner?;
        let kind = match (self.is_fn, self.takes_self) {
            (false, _) if self.is_constructor() => Kind::Constructor,
            (false, _) => Kind::Field,
            (true, true) => Kind::Method,
            (true, false) => Kind::Associated,
        };
        Some((kind, self.name))
    }

    /// The struct or enum of a method, associated function or constant.
    fn method_owner(&self) -> Option<&'a str> {
        self.owner.filter(|_| self.is_fn)
    }

    /// `line` is that of the first use in the merged file; only a constant's
    /// message has it.
    fn message(&self, files: &[RustFile], places: &[Place], line: Option<usize>) -> String {
        let (name, side, other) = (self.name, self.side.name(), self.side.other().name());
        let parent = self.parent.join("::");
        let rooted = files.get(self.file).is_some_and(|f| f.path.is_some())
            && places.get(self.file).is_some_and(|p| !p.unrooted);
        let root = if rooted { "crate::" } else { "" };
        let (what, item) = match self.owner {
            None => (format!("`{name}`"), name.to_string()),
            Some(owner) if self.is_fn => {
                let kind = if self.is_const {
                    "associated constant"
                } else if self.takes_self {
                    "method"
                } else {
                    "associated function"
                };
                (
                    format!("{kind} `{name}` of `{owner}`"),
                    format!("{owner}::{name}"),
                )
            }
            Some(owner) if self.is_constructor() => {
                (format!("constructor of `{owner}`"), format!("{owner}(..)"))
            }
            Some(owner) => (
                format!("field `{name}` of `{owner}`"),
                format!("{owner}.{name}"),
            ),
        };
        let at = line
            .filter(|_| self.is_const)
            .map(|line| format!(" (line {line})"))
            .unwrap_or_default();
        format!(
            "{side} made {what} private to `{parent}`, but {other} added a use of \
             `{root}{parent}::{item}`{at}"
        )
    }

    /// Whether a text that can't be parsed may hold the item, or `p.x` may be
    /// a field or method of what the struct derefs to.
    /// The same if such a text may put another module in the place of its own.
    fn may_be_another(&self, files: &[RustFile], opaque: &[&str]) -> bool {
        let moves = |s: &str| {
            (s.contains("use ") || s.contains("mod ")) && self.parent.iter().any(|m| mentions(s, m))
        };
        if opaque.iter().any(|s| moves(s)) {
            return true;
        }
        let Some(owner) = self.owner else {
            return may_define(opaque, "fn", self.name);
        };
        if self.is_fn
            && (may_define(opaque, "fn", self.name)
                || (self.is_const && may_define(opaque, "const", self.name))
                || opaque
                    .iter()
                    .any(|s| s.contains("impl") && mentions(s, owner)))
        {
            return true; // It may be a trait's method.
        }
        let derefs = |s: &str| s.contains("Deref") && s.contains(owner);
        may_define(opaque, "struct", owner)
            || may_define(opaque, "enum", owner)
            // No `Deref` provides a constructor.
            || (!self.is_constructor()
                && (opaque.iter().any(|s| derefs(s))
                    || files.iter().any(|f| derefs(f.src[MERGED]))))
    }
}

/// An item of a file: the inline modules around it, its struct or enum if it is
/// a member, and what it is, with its name.
type Key<'a> = (Vec<&'a str>, Option<&'a str>, Declared<'a>);

/// The `candidates` of each file that only one side made private; `None` when
/// a file can't be parsed again.
fn made_private<'a>(
    files: &[RustFile<'_, 'a>],
    places: &[Place<'a>],
    candidates: &[HashSet<Declared>],
) -> Option<Vec<Target<'a>>> {
    let mut out = Vec::new();
    for (file, ((f, place), wanted)) in files.iter().zip(places).zip(candidates).enumerate() {
        if wanted.is_empty() {
            continue;
        }
        // The reach of each declaration by version, whether it has a `self`, and
        // whether it is a constant; `None` for one we can't use.
        type Reaches<'a> = [Vec<Option<(Vec<&'a str>, (bool, bool))>>; 4];
        let mut found: BTreeMap<Key<'a>, Reaches<'a>> = BTreeMap::new();
        for v in [BASE, OURS, THEIRS, MERGED] {
            let src = f.src[v];
            walk(&*f.trees[v].get()?, |node| {
                if node.kind() == "ordered_field_declaration_list" {
                    for (key, reach) in tuple_items(node, src, &place.module, wanted) {
                        let entry = found.entry(key).or_default();
                        entry[v].push(reach.map(|r| (r, (false, false))));
                    }
                    return;
                }
                let Some(key) = item(node, src, wanted) else {
                    return;
                };
                let parent = [place.module.as_slice(), &key.0].concat();
                // An unclear one still counts, so that `only` sees twins.
                let is_const = node.kind() == "const_item";
                let takes_self = match key {
                    _ if unclear_attributes(node, src) => None,
                    (_, Some(_), (true, _)) if !is_const => takes_self(node, src),
                    _ => Some(false),
                };
                let reach = takes_self.and_then(|t| {
                    let reach = if is_const {
                        constant_reach(node, src, parent)
                    } else {
                        reach(visibility(node), src, parent)
                    };
                    Some((reach?, (t, is_const)))
                });
                found.entry(key).or_default()[v].push(reach);
            });
        }
        for ((scope, owner, (is_fn, name)), reaches) in found {
            let [Some(base), Some(ours), Some(theirs), Some(merged)] = reaches.map(only) else {
                continue;
            };
            let what = base.1;
            if [&ours, &theirs, &merged].iter().any(|d| d.1 != what) {
                continue;
            }
            let (takes_self, is_const) = what;
            let [base, ours, theirs, merged] = [base, ours, theirs, merged].map(|d| d.0);
            let (side, reach) = if theirs == base {
                (MergeSide::Ours, ours)
            } else if ours == base {
                (MergeSide::Theirs, theirs)
            } else {
                continue;
            };
            // A crate's root is seen by all of the crate, so nothing is
            // private to it: `parent` is never empty here.
            let parent = [place.module.as_slice(), &scope].concat();
            let narrower = reach.len() > base.len() && reach.starts_with(&base);
            if narrower && reach == parent && merged == reach {
                out.push(Target {
                    is_fn,
                    takes_self,
                    is_const,
                    name,
                    owner,
                    file,
                    scope,
                    parent,
                    reach: base,
                    side,
                });
            }
        }
    }
    Some(out)
}

/// The function, struct field, or method or constant of an inherent `impl` that
/// `node` declares in a module, if it is `wanted`.
fn item<'a>(node: Node, src: &'a str, wanted: &HashSet<Declared>) -> Option<Key<'a>> {
    let is_fn = match node.kind() {
        "function_item" | "const_item" => true,
        "field_declaration" => false,
        _ => return None,
    };
    let own = name(node, "name", src)
        .map(|n| (is_fn, n))
        .filter(|d| wanted.contains(d))?;
    let (outer, owner) = if is_fn {
        match block_of(node).filter(|b| b.kind() == "impl_item") {
            None if node.kind() == "const_item" => return None,
            None => (node, None),
            Some(block) => {
                let ty = block.child_by_field_name("type")?;
                if block.child_by_field_name("trait").is_some() || ty.kind() != "type_identifier" {
                    return None;
                }
                (block, Some(name(block, "type", src)?))
            }
        }
    } else {
        let owner = node.parent()?.parent()?;
        if owner.kind() != "struct_item" {
            return None;
        }
        (owner, Some(name(owner, "name", src)?))
    };
    match scope(outer, src)? {
        (scope, false) => Some((scope, owner, own)),
        _ => None,
    }
}

/// The `wanted` fields of the tuple struct with the field list `list`, in a file
/// that is `module`, and with any of them its constructor. Each with its
/// [`reach`]; `None` when that is unclear, also by an attribute.
fn tuple_items<'a>(
    list: Node,
    src: &'a str,
    module: &[&'a str],
    wanted: &HashSet<Declared>,
) -> Vec<(Key<'a>, Option<Vec<&'a str>>)> {
    if !INDICES.iter().any(|i| wanted.contains(&(false, *i))) {
        return Vec::new();
    }
    // Not an enum's variant.
    let owner = list.parent().filter(|p| p.kind() == "struct_item");
    let Some((owner, struct_name)) = owner.and_then(|o| Some((o, name(o, "name", src)?))) else {
        return Vec::new();
    };
    let Some((scope, false)) = scope(owner, src) else {
        return Vec::new();
    };
    let parent = [module, &scope].concat();
    let key = |name| (scope.clone(), Some(struct_name), (false, name));
    let parts = children(list);
    // One field less, or misread, shifts the numbers of those after it.
    let shifts = list.has_error()
        || parts.iter().any(|n| {
            n.kind() == "attribute_item" && text(*n, src).map_or(true, |text| text.contains("cfg"))
        });
    // The constructor is seen where the struct and every field are: the longest
    // of their reaches, which all are modules around the struct or its own.
    let mut narrowest = reach(visibility(owner), src, parent.clone());
    let mut out = Vec::new();
    let mut indices = INDICES.iter();
    let mut vis = None;
    for part in parts.into_iter().filter(Node::is_named) {
        match part.kind() {
            "attribute_item" => {}
            "visibility_modifier" => vis = Some(part),
            _ => {
                let vis = vis.take();
                // Attributes come before the visibility.
                let clear = !shifts && !unclear_attributes(vis.unwrap_or(part), src);
                let seen = clear.then(|| reach(vis, src, parent.clone())).flatten();
                narrowest = narrowest
                    .zip(seen.clone())
                    .map(|(a, b)| if b.len() > a.len() { b } else { a });
                // Fields past the last index still count for the constructor.
                if let Some(index) = indices.next().filter(|i| wanted.contains(&(false, **i))) {
                    out.push((key(*index), seen));
                }
            }
        }
    }
    if !out.is_empty() {
        out.push((key(CONSTRUCTOR), narrowest));
    }
    out
}

/// The item (`impl`, `trait`, `mod`) whose body directly holds `node`.
fn block_of(node: Node) -> Option<Node> {
    node.parent()
        .filter(|p| p.kind() == "declaration_list")?
        .parent()
}

/// Whether the function `node` of an inherent `impl` has a plain `self`. `None`
/// for a typed one, and without a [`plain_owner`].
fn takes_self(node: Node, src: &str) -> Option<bool> {
    let mut takes_self = false;
    for parameter in children(node.child_by_field_name("parameters")?) {
        let pattern = parameter.child_by_field_name("pattern");
        if pattern.is_some_and(|p| p.kind() == "self") {
            return None;
        }
        takes_self |= parameter.kind() == "self_parameter";
    }
    plain_owner(node, src).map(|_| takes_self)
}

/// The [`reach`] of the constant `node` of an inherent `impl`, in the module
/// `parent`: that of its struct or enum if it is narrower. `None` when either is
/// unclear, without a [`plain_owner`], and when the type alone is what keeps it
/// in its module.
fn constant_reach<'a>(node: Node, src: &str, parent: Vec<&'a str>) -> Option<Vec<&'a str>> {
    let ty = reach(visibility(plain_owner(node, src)?), src, parent.clone())?;
    let own = reach(visibility(node), src, parent.clone())?;
    if ty.len() <= own.len() {
        return Some(own);
    }
    (ty != parent).then_some(ty)
}

/// The struct or enum of the function or constant `node` of an inherent `impl`.
/// `None` unless it is surely a plain one of the same module, and no attribute
/// can change it or `node`.
fn plain_owner<'t>(node: Node<'t>, src: &str) -> Option<Node<'t>> {
    let block = block_of(node)?;
    let (owner, module) = (name(block, "type", src)?, block.parent()?);
    let mut types = children(module).into_iter().filter(|n| {
        matches!(
            n.kind(),
            "struct_item" | "enum_item" | "union_item" | "type_item"
        ) && name(*n, "name", src) == Some(owner)
    });
    let (Some(ty), None) = (types.next(), types.next()) else {
        return None;
    };
    let generic = |n: Node| n.child_by_field_name("type_parameters").is_some();
    // `K::make` is then the variant.
    let is_variant = || {
        let variants = ty.child_by_field_name("body").map(children);
        let own = name(node, "name", src);
        variants
            .into_iter()
            .flatten()
            .any(|n| n.kind() == "enum_variant" && name(n, "name", src) == own)
    };
    let clear = matches!(ty.kind(), "struct_item" | "enum_item")
        && !is_variant()
        && !generic(ty)
        && !generic(block)
        && [node, block, ty].iter().all(|n| only_harmless(*n, src));
    clear.then_some(ty)
}

/// Traits known to have no method that [`STD_METHODS`] doesn't list, by the last
/// segment of their path.
const STD_TRAITS: [&str; 14] = [
    "Clone",
    "Copy",
    "Debug",
    "Default",
    "Display",
    "Drop",
    "Eq",
    "From",
    "Hash",
    "Ord",
    "PartialEq",
    "PartialOrd",
    "Send",
    "Sync",
];

/// Modules of std without a trait that has methods.
const STD_TRAITLESS: [&str; 8] = [
    "cell",
    "collections",
    "env",
    "fs",
    "path",
    "rc",
    "sync",
    "time",
];

/// What a type may have from std's traits without an import of them: by
/// [`STD_TRAITS`], for free, or as what an `impl` of one in the prelude defines.
const STD_METHODS: [&str; 30] = [
    "as_mut",
    "as_ref",
    "borrow",
    "borrow_mut",
    "clamp",
    "clone",
    "clone_from",
    "clone_into",
    "cmp",
    "drop",
    "eq",
    "extend",
    "fmt",
    "ge",
    "gt",
    "hash",
    "into",
    "into_iter",
    "le",
    "lt",
    "max",
    "min",
    "ne",
    "next",
    "next_back",
    "partial_cmp",
    "to_owned",
    "to_string",
    "try_into",
    "type_id",
];

/// [`STD_METHODS`] for functions without a `self`.
const STD_FUNCTIONS: [&str; 5] = ["default", "from", "from_iter", "hash_slice", "try_from"];

/// Whether no attribute above `item` can change it or add code to it: each is
/// one the compiler knows, or derives [`STD_TRAITS`] alone.
fn only_harmless(item: Node, src: &str) -> bool {
    !has_attribute(item, src, |t| !is_harmless(t))
}

/// [`only_harmless`] for the text of one attribute, without its `#[`.
fn is_harmless(attribute: &str) -> bool {
    let Some((first, rest)) = word(attribute) else {
        return false;
    };
    let rest = rest.trim_start();
    match first {
        "doc" | "allow" | "expect" | "warn" | "deny" | "forbid" | "inline" | "must_use"
        | "repr" | "non_exhaustive" | "cold" | "track_caller" | "deprecated" => {
            !rest.starts_with("::")
        }
        "derive" => rest
            .strip_prefix('(')
            .and_then(|r| r.split_once(')'))
            .is_some_and(|(list, _)| {
                list.split(',')
                    .filter_map(|path| segments(path.trim()).pop())
                    .all(|name| name.is_empty() || STD_TRAITS.contains(&name))
            }),
        _ => false,
    }
}

/// The one usable declaration of a version.
fn only<T>(mut found: Vec<Option<T>>) -> Option<T> {
    match found.len() {
        1 => found.pop()?,
        _ => None,
    }
}

/// The module of this crate that can see an item of `parent` with the
/// visibility `vis`, with everything below it: `[]` for the whole crate. `None`
/// when unclear.
fn reach<'a>(vis: Option<Node>, src: &str, mut parent: Vec<&'a str>) -> Option<Vec<&'a str>> {
    let Some(vis) = vis else {
        return Some(parent);
    };
    let vis: String = text(vis, src)?.split_whitespace().collect();
    match vis.as_str() {
        "pub(self)" => Some(parent),
        "pub(super)" => {
            parent.pop()?;
            Some(parent)
        }
        "pub" | "pub(crate)" | "crate" => Some(Vec::new()),
        _ => None,
    }
}

/// Whether an attribute of `item`, its struct or a module around it may decide
/// if it exists or who sees it.
fn unclear_attributes(item: Node, src: &str) -> bool {
    let mut next = Some(item);
    while let Some(n) = next {
        // `#[visibility::make(pub)]` brings the `pub` back.
        if has_attribute(n, src, |t| {
            t.starts_with("cfg") || t.starts_with("visibility") || mentions(t, "pub")
        }) {
            return true;
        }
        next = n.parent();
    }
    false
}

/// Whether an attribute above `item` has a text that `is` accepts, given
/// without its `#[`.
fn has_attribute(item: Node, src: &str, is: impl Fn(&str) -> bool) -> bool {
    let mut above = item.prev_sibling();
    while let Some(n) = above.filter(|n| n.is_extra() || n.kind() == "attribute_item") {
        let found = n.kind() == "attribute_item"
            && text(n, src).is_some_and(|t| {
                is(t.trim_start_matches(|c: char| c == '#' || c == '[' || c.is_whitespace()))
            });
        if found {
            return true;
        }
        above = n.prev_sibling();
    }
    false
}

// ---------------------------------------------------------------- Uses

/// A path to a function, or to the struct or enum of a used member, as it is
/// written.
struct Written<'a> {
    path: Vec<&'a str>,
    /// The used member; `None` for a path to a function.
    member: Option<(Kind, &'a str)>,
    /// The inline modules around it.
    scope: Vec<&'a str>,
    /// Inside another item of that module (a function, an `impl`).
    nested: bool,
    /// The line it starts on, from 1.
    line: usize,
}

/// A name a `use` or `extern crate` binds.
struct Import<'a> {
    alias: &'a str,
    path: Vec<&'a str>,
    /// The inline modules around it; `None` inside a function.
    scope: Option<Vec<&'a str>>,
    /// Under a `#[cfg]` of its own.
    cfg: bool,
    /// Has a visibility modifier.
    passed_on: bool,
}

/// What one version of a file declares, and its uses of wanted names.
#[derive(Default)]
struct Facts<'a> {
    written: Vec<Written<'a>>,
    imports: Vec<Import<'a>>,
    /// Each `mod`: the inline modules around it, its name, and whether it has
    /// a body.
    mods: Vec<(Vec<&'a str>, &'a str, bool)>,
    /// The functions, constants and types of its modules, without those under a
    /// `#[cfg]`: the inline modules around each, and its name.
    plain: Vec<(Vec<&'a str>, &'a str)>,
    /// Has a glob import, wherever it is.
    any_glob: bool,
    /// The inline modules that pass on a glob import.
    globs: Vec<Vec<&'a str>>,
    /// The macro calls among a module's items: the inline modules around each,
    /// and its text.
    macros: Vec<(Vec<&'a str>, &'a str)>,
    /// Types, modules and macros, wherever they are.
    others: HashSet<&'a str>,
    /// What imports, items and type parameters inside other items bind.
    locals: HashSet<&'a str>,
    local_glob: bool,
    /// The wanted names of functions and constants that a trait, or an `impl` of
    /// one, has.
    trait_fns: HashSet<&'a str>,
    /// Each function and constant with a wanted name in an `impl` without a
    /// trait: the last segment of its type, and its name.
    own_fns: Vec<(&'a str, &'a str)>,
    /// Each `impl` of a trait not in [`STD_TRAITS`]: the last segment of its
    /// type, or `None` when it is for any type (`impl<T> X for T`).
    trait_impls: Vec<Option<&'a str>>,
    /// The text of each `macro_rules!`.
    macro_rules: Vec<&'a str>,
    /// What a bare `K(1)` may be instead of a constructor: functions, constants
    /// and statics, wherever they are, and locals. Only read for a wanted one.
    values: HashSet<&'a str>,
}

impl<'a> Facts<'a> {
    fn new(f: &RustFile<'_, 'a>, v: usize, wanted: &HashSet<Declared>) -> Option<Self> {
        let mut facts = Facts::default();
        let src = f.src[v];
        let tree = f.trees[v].get()?;
        let mut locals = Locals {
            src,
            found: HashMap::new(),
        };
        // The end of the last `use` or visibility: their paths are no code.
        let mut skip = 0;
        let constructors = wanted.contains(&(false, CONSTRUCTOR));
        walk(&tree, |node| match node.kind() {
            "use_declaration" => {
                skip = node.end_byte();
                facts.add_use(node, src, wanted);
            }
            "visibility_modifier" => skip = skip.max(node.end_byte()),
            "scoped_identifier" => {
                if node.start_byte() >= skip && !is_prefix(node) {
                    let path = text(node, src).map(segments).unwrap_or_default();
                    facts.add_associated(&path, node, src, wanted);
                    facts.add_fn(path, node, src, wanted);
                }
            }
            "struct_expression" | "struct_pattern" => {
                for field in named_fields(node, src) {
                    if wanted.contains(&(false, field)) {
                        let ty = node
                            .child_by_field_name("name")
                            .or_else(|| node.child_by_field_name("type"));
                        facts.add_member(ty, (Kind::Field, field), node, src);
                    }
                }
            }
            "field_expression" => {
                let kind = if is_called(node) {
                    Kind::Method
                } else {
                    Kind::Field
                };
                let member = name(node, "field", src)
                    .filter(|n| wanted.contains(&(kind == Kind::Method, *n)));
                if let Some(member) = member {
                    let ty = locals.type_of_value(node);
                    facts.add_member(ty, (kind, member), node, src);
                }
            }
            "function_item" | "function_signature_item" => {
                facts.add_trait_fn(node, src, wanted);
                facts.add_plain(node, src);
                if constructors {
                    facts.add_value(node, src);
                }
            }
            "const_item" | "static_item" => {
                facts.add_trait_fn(node, src, wanted);
                facts.add_plain(node, src);
                if constructors {
                    facts.add_value(node, src);
                }
            }
            "call_expression" | "tuple_struct_pattern" if constructors => {
                facts.add_constructor(node, src);
            }
            "identifier" if constructors => {
                let binds = node.parent().is_some_and(|p| {
                    p.kind() == "closure_parameters"
                        || p.child_by_field_name("pattern") == Some(node)
                });
                if binds {
                    facts.values.extend(plain_text(node, src));
                }
            }
            _ => facts.add_item(node, src),
        });
        Some(facts)
    }

    fn add_fn(&mut self, path: Vec<&'a str>, node: Node, src: &'a str, wanted: &HashSet<Declared>) {
        if path.last().is_some_and(|n| wanted.contains(&(true, *n))) {
            self.add_written(path, None, node, src);
        }
    }

    /// A path in code to an associated function or constant, `K::make`, is a use
    /// of `K`.
    fn add_associated(
        &mut self,
        path: &[&'a str],
        node: Node,
        src: &'a str,
        wanted: &HashSet<Declared>,
    ) {
        let Some((name, owner)) = path.split_last() else {
            return;
        };
        if wanted.contains(&(true, *name)) {
            self.add_written(owner.to_vec(), Some((Kind::Associated, *name)), node, src);
        }
    }

    fn add_member(&mut self, ty: Option<Node>, member: (Kind, &'a str), node: Node, src: &'a str) {
        if let Some(path) = ty.and_then(|t| type_path(t, src)) {
            self.add_written(path, Some(member), node, src);
        }
    }

    /// The call or pattern `node` may be of a tuple struct's constructor.
    fn add_constructor(&mut self, node: Node, src: &'a str) {
        let named = match node.kind() {
            "call_expression" => node.child_by_field_name("function").and_then(|f| {
                if f.kind() == "generic_function" {
                    f.child_by_field_name("function") // `K::<u8>(1)`
                } else {
                    Some(f)
                }
            }),
            _ => node.child_by_field_name("type"),
        };
        self.add_member(named, (Kind::Constructor, CONSTRUCTOR), node, src);
    }

    fn add_value(&mut self, node: Node, src: &'a str) {
        // One of an `impl` or `trait` is only found by a longer path.
        if !block_of(node).is_some_and(|b| matches!(b.kind(), "impl_item" | "trait_item")) {
            self.values.extend(name(node, "name", src));
        }
    }

    fn add_trait_fn(&mut self, node: Node, src: &'a str, wanted: &HashSet<Declared>) {
        let Some(name) = name(node, "name", src).filter(|n| wanted.contains(&(true, *n))) else {
            return;
        };
        let block = block_of(node)
            .filter(|b| b.kind() == "impl_item" && b.child_by_field_name("trait").is_none());
        let ty = block
            .and_then(|b| type_path(b.child_by_field_name("type")?, src))
            .and_then(|mut path| path.pop());
        self.own_fns.extend(ty.map(|ty| (ty, name)));
        // An attribute can make an inherent `impl` a trait's (`#[ext]`).
        let provides = block_of(node).is_some_and(|b| match b.kind() {
            "trait_item" => true,
            "impl_item" => b.child_by_field_name("trait").is_some() || !only_harmless(b, src),
            _ => false,
        });
        if provides {
            self.trait_fns.insert(name);
        }
    }

    fn add_plain(&mut self, node: Node, src: &'a str) {
        let Some(name) = name(node, "name", src) else {
            return;
        };
        // Not a method: it is no item of the module.
        if block_of(node).is_some_and(|b| b.kind() != "mod_item")
            || has_attribute(node, src, |t| t.starts_with("cfg"))
        {
            return;
        }
        if let Some((scope, false)) = scope(node, src) {
            self.plain.push((scope, name));
        }
    }

    fn add_trait_impl(&mut self, node: Node, src: &'a str) {
        let last = |field| {
            let ty = node.child_by_field_name(field)?;
            type_path(ty, src)?.pop()
        };
        if node.child_by_field_name("trait").is_none()
            || last("trait").is_some_and(|t| STD_TRAITS.contains(&t))
        {
            return;
        }
        let Some(ty) = last("type") else { return };
        let any = node
            .child_by_field_name("type_parameters")
            .and_then(|p| text(p, src))
            .is_some_and(|p| mentions(p, ty));
        self.trait_impls.push((!any).then_some(ty));
    }

    fn add_written(
        &mut self,
        path: Vec<&'a str>,
        member: Option<(Kind, &'a str)>,
        node: Node,
        src: &'a str,
    ) {
        if let Some((scope, nested)) = scope(node, src) {
            self.written.push(Written {
                path,
                member,
                scope,
                nested,
                line: node.start_position().row + 1,
            });
        }
    }

    fn add_item(&mut self, node: Node, src: &'a str) {
        match node.kind() {
            "mod_item" => {
                let Some(name) = name(node, "name", src) else {
                    return;
                };
                self.others.insert(name);
                match scope(node, src) {
                    Some((scope, false)) => {
                        let inline = node.child_by_field_name("body").is_some();
                        self.mods.push((scope, name, inline));
                    }
                    _ => {
                        self.locals.insert(name);
                    }
                }
            }
            "struct_item" | "union_item" | "enum_item" | "type_item" | "trait_item"
            | "type_parameter" => {
                let name = name(node, "name", src);
                self.others.extend(name);
                // A module's own type can't share its name with an import there.
                if !matches!(scope(node, src), Some((_, false))) {
                    self.locals.extend(name);
                }
                if !matches!(node.kind(), "trait_item" | "type_parameter") {
                    self.add_plain(node, src);
                }
            }
            "macro_definition" => {
                self.others.extend(name(node, "name", src));
                self.macro_rules.extend(text(node, src));
            }
            "impl_item" => self.add_trait_impl(node, src),
            "extern_crate_declaration" => {
                let bound = name(node, "alias", src).or_else(|| name(node, "name", src));
                // Its path leads to no module of this crate.
                self.bind(bound, vec![""], node, src);
            }
            "macro_invocation" => {
                // `m!();` at the top of a file is an expression.
                let item = node
                    .parent()
                    .filter(|p| p.kind() == "expression_statement")
                    .unwrap_or(node);
                if let (Some((scope, false)), Some(text)) = (scope(item, src), text(node, src)) {
                    self.macros.push((scope, text));
                }
            }
            _ => {}
        }
    }

    /// The import `item` binds `alias` to `path`.
    fn bind(&mut self, alias: Option<&'a str>, path: Vec<&'a str>, item: Node, src: &'a str) {
        let Some(alias) = alias else { return };
        let scope = scope(item, src).and_then(|(s, nested)| (!nested).then_some(s));
        if scope.is_none() {
            self.locals.insert(alias);
        }
        self.imports.push(Import {
            alias,
            path,
            scope,
            cfg: has_attribute(item, src, |t| t.starts_with("cfg")),
            passed_on: visibility(item).is_some(),
        });
    }

    fn add_use(&mut self, item: Node, src: &'a str, wanted: &HashSet<Declared>) {
        let Some(arg) = item.child_by_field_name("argument") else {
            return;
        };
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
                    let path = match node.child_by_field_name("path") {
                        Some(path) => joined(Some(path)),
                        None => vec![""], // `use ::{a::b}`: other crates.
                    };
                    todo.extend(node.child_by_field_name("list").map(|l| (l, path)));
                }
                "use_wildcard" => {
                    self.any_glob = true;
                    match scope(item, src) {
                        Some((s, false)) if visibility(item).is_some() => self.globs.push(s),
                        Some((_, false)) => {}
                        _ => self.local_glob = true,
                    }
                }
                "identifier" | "scoped_identifier" | "self" | "use_as_clause" => {
                    let mut path = joined(match node.kind() {
                        "use_as_clause" => node.child_by_field_name("path"),
                        _ => Some(node),
                    });
                    if path.last() == Some(&"self") {
                        path.pop(); // `use a::{self}` binds the module `a`.
                    } else {
                        self.add_fn(path.clone(), item, src, wanted);
                    }
                    let bound = name(node, "alias", src).or(path.last().copied());
                    self.bind(bound, path, item, src);
                }
                _ => {}
            }
        }
    }

    fn declares(&self, scope: &[&str], name: &str) -> bool {
        self.mods.iter().any(|(s, n, _)| s == scope && *n == name)
    }

    /// The full path that `w`, written in the file at `place`, leads to.
    /// `None` when that is unclear.
    fn resolve(&self, w: &Written<'a>, place: &Place<'a>) -> Option<Vec<&'a str>> {
        let (first, rest) = w.path.split_first()?;
        // An import of a struct with a private constructor binds the type alone.
        if rest.is_empty()
            && w.member == Some((Kind::Constructor, CONSTRUCTOR))
            && (self.any_glob
                || self.values.contains(first)
                || matches!(*first, "Some" | "Ok" | "Err"))
        {
            return None;
        }
        let keyword = matches!(*first, "crate" | "self" | "super");
        if !keyword && w.nested && (self.local_glob || self.locals.contains(first)) {
            return None; // It may be a local item.
        }
        if keyword || self.declares(&w.scope, first) {
            return self.follow(&w.path, &w.scope, place);
        }
        let mut bound = self.imports.iter().filter(|i| i.alias == *first);
        let import = bound.next().filter(|i| !i.cfg)?;
        if bound.next().is_some() || import.scope.as_ref() != Some(&w.scope) {
            return None;
        }
        let mut path = self.follow(&import.path, &w.scope, place)?;
        path.extend(rest);
        Some(path)
    }

    /// The full path that `path`, written in inline module `scope`, leads to
    /// through modules alone.
    fn follow(
        &self,
        path: &[&'a str],
        scope: &[&'a str],
        place: &Place<'a>,
    ) -> Option<Vec<&'a str>> {
        let (first, rest) = path.split_first()?;
        let mut full = [place.module.as_slice(), scope].concat();
        match *first {
            "crate" if place.unrooted => return None,
            "crate" => full.clear(),
            "self" => {}
            "super" => {
                full.pop()?;
            }
            child if self.declares(scope, child) => full.push(child),
            _ => return None, // Another crate or an import.
        }
        for seg in rest {
            match *seg {
                "super" => {
                    full.pop()?;
                }
                seg => full.push(seg),
            }
        }
        Some(full)
    }
}

fn visibility(item: Node) -> Option<Node> {
    children(item)
        .into_iter()
        .find(|n| n.kind() == "visibility_modifier")
}

/// Whether a scoped name is only the start of a longer path, also of one with
/// type arguments (`a::T::<u8>::new`).
fn is_prefix(node: Node) -> bool {
    let generic = |n: &Node| {
        matches!(
            n.kind(),
            "generic_type" | "generic_type_with_turbofish" | "generic_function"
        )
    };
    let parent = node.parent();
    let above = match parent.filter(generic) {
        Some(n) => n.parent(),
        None => parent,
    };
    above.is_some_and(|n| matches!(n.kind(), "scoped_identifier" | "scoped_type_identifier"))
}

/// Whether the field expression `node` names a method: `p.x()`, `p.x::<T>()`,
/// but not `p.0()`, which calls what the field holds.
fn is_called(node: Node) -> bool {
    let numbered = node
        .child_by_field_name("field")
        .is_some_and(|f| f.kind() == "integer_literal");
    !numbered
        && node.parent().is_some_and(|p| {
            matches!(p.kind(), "call_expression" | "generic_function")
                && p.child_by_field_name("function") == Some(node)
        })
}

/// The fields a struct literal or pattern names.
fn named_fields<'a>(node: Node, src: &'a str) -> Vec<&'a str> {
    let list = node.child_by_field_name("body").unwrap_or(node);
    children(list)
        .into_iter()
        .filter_map(|n| match n.kind() {
            "field_initializer" => name(n, "field", src),
            "field_pattern" => name(n, "name", src),
            "shorthand_field_initializer" => {
                let own = children(n).into_iter().find(|c| c.kind() == "identifier")?;
                plain_text(own, src)
            }
            _ => None,
        })
        .collect()
}

/// The text of the identifier `node`, without `r#`.
fn plain_text<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    text(node, src).map(|t| t.strip_prefix("r#").unwrap_or(t))
}

/// The path of the type `node`, behind references and without type arguments.
fn type_path<'a>(mut node: Node, src: &'a str) -> Option<Vec<&'a str>> {
    loop {
        match node.kind() {
            "reference_type" | "generic_type" | "generic_type_with_turbofish" => {
                node = node.child_by_field_name("type")?;
            }
            "type_identifier" | "scoped_type_identifier" | "identifier" | "scoped_identifier" => {
                return text(node, src).map(segments);
            }
            _ => return None,
        }
    }
}

/// Looks up the locals of a file's functions.
struct Locals<'t, 'a> {
    src: &'a str,
    /// By function and name: the parameter or `let` that alone binds the name.
    found: HashMap<(usize, &'a str), Option<Node<'t>>>,
}

impl<'t, 'a> Locals<'t, 'a> {
    /// The written type of the local whose field the field expression `node`
    /// reads. `None` when that is unclear.
    fn type_of_value(&mut self, node: Node<'t>) -> Option<Node<'t>> {
        let value = node.child_by_field_name("value")?;
        if value.kind() != "identifier" {
            return None;
        }
        let local = text(value, self.src)?;
        let mut func = node.parent()?;
        while func.kind() != "function_item" {
            func = func.parent()?;
        }
        let src = self.src;
        let binder = (*self
            .found
            .entry((func.id(), local))
            .or_insert_with(|| only_binder(func, local, src)))?;
        let around = binder.parent()?;
        let seen = match binder.kind() {
            "parameter" => func.child_by_field_name("parameters") == Some(around),
            _ => {
                binder.end_byte() <= node.start_byte()
                    && around.byte_range().contains(&node.start_byte())
            }
        };
        seen.then(|| binder.child_by_field_name("type")).flatten()
    }
}

/// The parameter or `let` of `func` that binds `local` as a whole, if nothing
/// else in it binds that name.
fn only_binder<'t>(func: Node<'t>, local: &str, src: &str) -> Option<Node<'t>> {
    let mut only = None;
    let mut count = 0;
    let mut stack = vec![func];
    while let Some(n) = stack.pop() {
        let patterns = match n.kind() {
            "let_declaration" | "let_condition" | "parameter" | "for_expression" => {
                n.child_by_field_name("pattern").into_iter().collect()
            }
            "match_pattern" => vec![n],
            // Its typed parameters are `parameter` nodes of their own.
            "closure_parameters" => children(n)
                .into_iter()
                .filter(|p| p.is_named() && p.kind() != "parameter")
                .collect(),
            _ => Vec::new(),
        };
        for pattern in patterns {
            let unclear = any_binder(pattern, |b| {
                if b.kind() == "macro_invocation" {
                    return true; // It may bind any name.
                }
                count += usize::from(text(b, src) == Some(local));
                false
            });
            if unclear {
                return None;
            }
            let whole = pattern.kind() == "identifier" && text(pattern, src) == Some(local);
            if whole && matches!(n.kind(), "let_declaration" | "parameter") {
                only = Some(n);
            }
        }
        let mut c = n.walk();
        stack.extend(n.named_children(&mut c));
    }
    only.filter(|_| count == 1)
}

/// A use whose path is known.
struct Use<'a> {
    /// The module it is written in.
    at: Vec<&'a str>,
    /// The full path of the function, or of the member's struct or enum.
    path: Vec<&'a str>,
    /// See [`Written::member`].
    member: Option<(Kind, &'a str)>,
    /// See [`Written::line`].
    line: usize,
}

/// The files of the merge in one version.
struct Version<'m, 't, 'a> {
    files: &'m [RustFile<'t, 'a>],
    places: &'m [Place<'a>],
    /// What each file holds, empty for one that matters to no target.
    facts: Vec<Facts<'a>>,
    uses: Vec<Vec<Use<'a>>>,
}

impl<'m, 't, 'a> Version<'m, 't, 'a> {
    /// Read version `v`: all files of the merged text, and of the others only
    /// those with one of the `wanted` names.
    fn new(
        files: &'m [RustFile<'t, 'a>],
        places: &'m [Place<'a>],
        v: usize,
        wanted: &HashSet<Declared>,
    ) -> Option<Self> {
        let facts = files
            .iter()
            .map(|f| {
                let src = f.src[v];
                let used = || wanted.iter().any(|(_, name)| src.contains(name));
                if src.is_empty() || (v != MERGED && !used()) {
                    return Some(Facts::default());
                }
                Facts::new(f, v, wanted)
            })
            .collect::<Option<Vec<_>>>()?;
        let uses = facts
            .iter()
            .zip(places)
            .map(|(facts, place)| {
                let known = |w: &Written<'a>| {
                    Some(Use {
                        at: [place.module.as_slice(), &w.scope].concat(),
                        path: facts.resolve(w, place)?,
                        member: w.member,
                        line: w.line,
                    })
                };
                facts.written.iter().filter_map(known).collect()
            })
            .collect();
        Some(Version {
            files,
            places,
            facts,
            uses,
        })
    }

    /// How many uses of `t` in `file` base allowed, but not `t`'s module.
    fn out_of_reach(&self, t: &Target<'a>, file: usize) -> usize {
        self.lines_out_of_reach(t, file).len()
    }

    /// The line of each use that [`Self::out_of_reach`] counts.
    fn lines_out_of_reach(&self, t: &Target<'a>, file: usize) -> Vec<usize> {
        let (Some(place), Some(home), Some(uses)) = (
            self.places.get(file),
            self.places.get(t.file),
            self.uses.get(file),
        ) else {
            return Vec::new();
        };
        // `lib.rs` and `main.rs` are roots of two crates.
        if file != t.file && (place.krate != home.krate || home.module.is_empty()) {
            return Vec::new();
        }
        let last = t.owner.unwrap_or(t.name);
        let member = t.member();
        uses.iter()
            .filter(|u| {
                u.member == member
                    && u.path.strip_prefix(t.parent.as_slice()) == Some(&[last])
                    && !u.at.starts_with(&t.parent)
                    && u.at.starts_with(&t.reach)
            })
            .map(|u| u.line)
            .collect()
    }

    /// Whether a path to `t` may lead somewhere else: its module may offer
    /// something else of a function's name, a trait may provide a method, or
    /// another file may be that module, or bind it or a module above it.
    fn unclear(&self, t: &Target<'a>) -> bool {
        let (Some(home), Some(own)) = (self.places.get(t.file), self.facts.get(t.file)) else {
            return true;
        };
        if t.owner.is_none() && own.offers_another(t) {
            return true;
        }
        if t.method_owner()
            .is_some_and(|owner| self.trait_may_provide(owner, t) || self.has_twin(owner, t))
        {
            return true;
        }
        let leads_to_parent = |place: &Place<'a>, scope: &[&'a str], name: &'a str| {
            t.parent
                .starts_with(&[place.module.as_slice(), scope, &[name]].concat())
        };
        self.files
            .iter()
            .zip(self.places)
            .zip(&self.facts)
            .enumerate()
            .filter(|(_, ((f, place), _))| place.krate == home.krate && !f.src[MERGED].is_empty())
            .any(|(file, ((_, place), facts))| {
                let other = file != t.file;
                (other && place.module == home.module)
                    || facts.mods.iter().any(|(scope, name, inline)| {
                        other && *inline && leads_to_parent(place, scope, name)
                    })
                    || facts.imports.iter().any(|i| {
                        i.scope.as_ref().is_some_and(|scope| {
                            leads_to_parent(place, scope, i.alias)
                                && !facts.declares(scope, i.alias)
                        })
                    })
            })
    }

    /// Whether `file` may bring a trait into scope that the merge's files don't
    /// show: by a glob import, or by one of something unknown.
    fn may_import_trait(&self, file: usize) -> bool {
        let (Some(facts), Some(place)) = (self.facts.get(file), self.places.get(file)) else {
            return true;
        };
        facts.any_glob
            || facts
                .imports
                .iter()
                .any(|i| !facts.imports_plain_std(i) && !self.imports_plain(facts, place, i))
    }

    /// Whether `import` is of another crate, or of a module, function, constant
    /// or type in the merge's files.
    fn imports_plain(&self, facts: &Facts<'a>, place: &Place<'a>, import: &Import<'a>) -> bool {
        if import.path == [""] {
            return true; // `extern crate x;`
        }
        let scope = match &import.scope {
            Some(scope) => scope.as_slice(),
            None if import.path.first() == Some(&"crate") => &[],
            None => return false,
        };
        let Some(full) = facts.follow(&import.path, scope, place) else {
            return false;
        };
        let Some((name, module)) = full.split_last() else {
            return true; // The crate itself.
        };
        self.places
            .iter()
            .zip(&self.facts)
            .zip(self.files)
            .filter(|((p, _), f)| p.krate == place.krate && !f.src[MERGED].is_empty())
            .any(|((p, held), _)| {
                let is_it = |s: &[&str], n: &str| {
                    n == *name
                        && module.strip_prefix(p.module.as_slice()) == Some(s)
                        // `lib.rs` and `main.rs` are roots of two crates.
                        && (!module.is_empty() || std::ptr::eq(held, facts))
                };
                p.module.starts_with(&full)
                    || held.plain.iter().any(|(s, n)| is_it(s, n))
                    || held.mods.iter().any(|(s, n, _)| is_it(s, n))
            })
    }

    /// Whether another `impl` of an `owner` may have the associated function or
    /// constant `t`.
    fn has_twin(&self, owner: &str, t: &Target<'a>) -> bool {
        let same = |f: &Facts<'a>| {
            let fns = f.own_fns.iter();
            fns.filter(|(ty, name)| *name == t.name && f.may_name(ty, owner))
                .count()
        };
        !t.takes_self && self.facts.iter().map(same).sum::<usize>() > 1
    }

    /// Whether `k.name()` or `K::name()` on an `owner` may be a trait's function,
    /// which the compiler takes when the struct's own is private.
    fn trait_may_provide(&self, owner: &str, t: &Target<'a>) -> bool {
        let name = t.name;
        STD_METHODS.contains(&name)
            || (!t.takes_self && STD_FUNCTIONS.contains(&name))
            || self.facts.iter().any(|f| {
                let is_owner = |ty: &str| f.may_name(ty, owner);
                f.trait_fns.contains(name)
                    || f.trait_impls.iter().any(|ty| ty.map_or(true, is_owner))
                    || f.macro_rules.iter().any(|text| mentions(text, name))
                    || f.macros
                        .iter()
                        .any(|(_, text)| mentions(text, owner) || mentions(text, name))
            })
    }
}

impl<'a> Facts<'a> {
    /// Whether the type name `ty` may be the type `owner`, or an import of it.
    fn may_name(&self, ty: &str, owner: &str) -> bool {
        ty == owner
            || self
                .imports
                .iter()
                .any(|i| i.alias == ty && i.path.last() == Some(&owner))
    }

    /// Whether `import` is of a module or type of std, or of a trait there whose
    /// methods [`STD_METHODS`] lists.
    fn imports_plain_std(&self, import: &Import<'a>) -> bool {
        let [krate @ ("std" | "core" | "alloc"), module, rest @ ..] = import.path.as_slice() else {
            return false;
        };
        // The root of std has no trait.
        let plain = STD_TRAITLESS.contains(module)
            || rest.last().map_or(true, |name| STD_TRAITS.contains(name));
        plain
            && !self.mods.iter().any(|(_, name, _)| name == krate)
            && !self.imports.iter().any(|i| i.alias == *krate)
    }

    /// Whether an import of the function `t` from its module, whose file this
    /// is, may be of a type, module or macro with its name.
    fn offers_another(&self, t: &Target<'a>) -> bool {
        self.others.contains(t.name)
            || self.globs.contains(&t.scope)
            || self
                .macros
                .iter()
                .any(|(s, text)| *s == t.scope && mentions(text, t.name))
            || self
                .imports
                .iter()
                .any(|i| i.passed_on && i.alias == t.name && i.scope.as_ref() == Some(&t.scope))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `side` may have made private, on either side of the merge.
    fn found(base: &str, side: &str) -> Vec<(bool, String)> {
        let sorted = |src: [&str; 4]| {
            let mut out: Vec<_> = candidates(src)
                .into_iter()
                .map(|(is_fn, name)| (is_fn, name.to_string()))
                .collect();
            out.sort();
            out
        };
        let ours = sorted([base, side, base, side]);
        assert_eq!(ours, sorted([base, base, side, side]), "{base}\n{side}");
        // The merge kept the `pub`.
        assert_eq!(sorted([base, side, base, base]), [], "{base}\n{side}");
        ours
    }

    #[test]
    fn a_dropped_pub_is_a_candidate() {
        for (base, side, want) in [
            ("pub fn load() {}", "fn load() {}", (true, "load")),
            ("pub(crate) fn load() {}", "fn load() {}", (true, "load")),
            (
                "pub const unsafe extern \"C\" fn load() {}",
                "const unsafe extern \"C\" fn load() {}",
                (true, "load"),
            ),
            (
                "pub async fn r#load() {}",
                "async fn r#load() {}",
                (true, "load"),
            ),
            (
                "impl K {\n    pub fn load(&self) {}\n}",
                "impl K {\n    fn load(&self) {}\n}",
                (true, "load"),
            ),
            (
                "struct P {\n    pub x: i32,\n}",
                "struct P {\n    x: i32,\n}",
                (false, "x"),
            ),
            (
                "pub struct P { pub x: i32, pub y: i32 }",
                "pub struct P { pub x: i32, y: i32 }",
                (false, "y"),
            ),
            (
                "struct P { pub(crate) x : i32 }",
                "struct P { x : i32 }",
                (false, "x"),
            ),
            ("struct P(pub i32);", "struct P(i32);", (false, "0")),
            (
                "struct P(pub(crate) i32,);",
                "struct P(i32,);",
                (false, "0"),
            ),
            (
                "struct r#P(pub A, pub B);",
                "struct r#P(pub A, B);",
                (false, "1"),
            ),
            (
                "struct P(pub (A, B), C);",
                "struct P((A, B), C);",
                (false, "0"),
            ),
            (
                "struct P([u8; 2], pub B);",
                "struct P([u8; 2], B);",
                (false, "1"),
            ),
            (
                "struct P<F: Fn(A, B) -> C, D>(pub F, D) where D: E;",
                "struct P<F: Fn(A, B) -> C, D>(F, D) where D: E;",
                (false, "0"),
            ),
            (
                "struct P(fn(A, B) -> C, pub M<A, B>);",
                "struct P(fn(A, B) -> C, M<A, B>);",
                (false, "1"),
            ),
            (
                "struct P /* a, ( */ (\n    // é, (\n    A,\n    /* b, */ pub B,\n);",
                "struct P /* a, ( */ (\n    // é, (\n    A,\n    /* b, */ B,\n);",
                (false, "1"),
            ),
            (
                "struct P(#[a(b = \"]é\\\"\", c)] A, #[d] pub B);",
                "struct P(#[a(b = \"]é\\\"\", c)] A, #[d] B);",
                (false, "1"),
            ),
            ("struct É(pub Ü, é::Ö);", "struct É(Ü, é::Ö);", (false, "0")),
            (
                "struct A;\nstruct B {}\n// a struct of\nstruct P(pub i32);",
                "struct A;\nstruct B {}\n// a struct of\nstruct P(i32);",
                (false, "0"),
            ),
        ] {
            assert_eq!(found(base, side), [(want.0, want.1.to_string())], "{base}");
        }
    }

    #[test]
    fn other_edits_give_no_candidate() {
        let base = "pub fn load() -> i32 {\n    1\n}\n\npub struct P {\n    pub x: i32,\n}\n";
        for (name, side) in [
            ("unchanged", base.to_string()),
            ("body", base.replace('1', "2")),
            ("type", base.replace("x: i32", "x: u8")),
            ("added", format!("{base}pub fn g() {{}}\nfn h() {{}}\n")),
            (
                "deleted fn",
                base.replace("pub fn load() -> i32 {\n    1\n}\n", ""),
            ),
            ("deleted field", base.replace("    pub x: i32,\n", "")),
            ("limited fn", base.replace("pub fn", "pub(crate) fn")),
            ("limited field", base.replace("pub x", "pub(super) x")),
            ("struct made private", base.replace("pub struct", "struct")),
            ("renamed", base.replace("load", "loader")),
        ] {
            assert_eq!(found(base, &side), [], "{name}");
        }
        for (base, side) in [
            ("pub const X: i32 = 1;", "const X: i32 = 1;"),
            ("pub use x::y;", "use x::y;"),
            ("struct P(pub i32);", "struct P(pub i64);"),
            ("struct P(pub i32);", "struct P(pub(crate) i32);"),
            ("struct P(pub i32);", "struct P();"),
            ("struct P(pub i32);", "struct P;"),
            ("struct P(pub i32);", "struct P"),
            ("struct P(pub i32);", "struct P(é"),
            ("struct P(pub i32);", ""),
            ("struct P(A, pub i32);", "struct P(A);"),
            ("pub struct P(pub i32);", "struct P(pub i32);"),
            ("struct P(pub i32);", "struct Q(i32);"),
            ("structP(pub i32);", "structP(i32);"),
            ("enum E { A(pub i32) }", "enum E { A(i32) }"),
            ("// pub", "// "),
            ("pub", ""),
            ("pub(", "("),
            ("pub é", "é"),
        ] {
            assert_eq!(found(base, side), [], "{base}");
        }
    }

    #[test]
    fn fields_past_the_twelfth_are_ignored() {
        let with = |last: &str| format!("struct P({}{last});", "A, ".repeat(11));
        let want = [(false, "11".to_string())];
        assert_eq!(found(&with("pub B"), &with("B")), want);
        assert_eq!(found(&with("A, pub B"), &with("A, B")), []);
    }

    #[test]
    fn any_cut_of_a_tuple_struct_is_read() {
        let src = "struct É<'a, F: Fn(u8) -> [u8; 2]>(#[a = \"é\\\"]\"] pub &'a É, /* é */ F);";
        assert_eq!(tuple_fields(src).len(), 2);
        for (i, _) in src.char_indices() {
            tuple_fields(&src[..i]);
            tuple_fields(&src[i..]);
        }
    }

    /// The constants `side` may have made private, on either side of the merge.
    fn constants(base: &str, side: &str) -> Vec<String> {
        let sorted = |src: [&str; 4]| {
            let mut out = HashSet::new();
            narrowed_constants(src, &mut out);
            assert!(out.iter().all(|(is_fn, _)| *is_fn));
            let mut out: Vec<_> = out.into_iter().map(|(_, n)| n.to_string()).collect();
            out.sort();
            out
        };
        let ours = sorted([base, side, base, side]);
        assert_eq!(ours, sorted([base, base, side, side]), "{base}\n{side}");
        // The merge kept the `pub`.
        assert!(sorted([base, side, base, base]).is_empty(), "{base}");
        ours
    }

    #[test]
    fn a_constants_dropped_pub_is_a_candidate() {
        for (base, side, name) in [
            ("pub const N: u8 = 1;", "const N: u8 = 1;", "N"),
            ("pub(crate) const N: u8 = 1;", "const N: u8 = 1;", "N"),
            (
                "pub ( in a::b ) const N : u8 = 1;",
                "const N : u8 = 1;",
                "N",
            ),
            ("pub const r#N: u8 = 1;", "const r#N: u8 = 1;", "N"),
            ("pub\nconst\nN: u8 = 1;", "const\nN: u8 = 1;", "N"),
            ("pub const É: &str = \"é\";", "const É: &str = \"é\";", "É"),
            (
                "pub const N: u8 = 1; } impl Z { pub const N: u8 = 1;",
                "const N: u8 = 1; } impl Z { pub const N: u8 = 1;",
                "N",
            ),
        ] {
            let of = |text: &str| format!("impl K {{ {text} }}");
            assert_eq!(constants(&of(base), &of(side)), [name], "{base}");
        }
    }

    #[test]
    fn other_edits_give_no_constant() {
        for (base, side) in [
            (
                "impl K { pub const N: u8 = 1; }",
                "impl K { pub const N: u8 = 2; }",
            ),
            (
                "impl K { pub const N: u8 = 1; }",
                "impl K { pub(crate) const N: u8 = 1; }",
            ),
            ("impl K { pub const N: u8 = 1; }", "impl K {}"),
            (
                "impl K { pub const N: u8 = 1; }",
                "impl K { const NO: u8 = 1; }",
            ),
            ("impl K { pub const N: u8 = 1; }", "impl K { fn N() {} }"),
            (
                "impl K { pub const fn n() {} }",
                "impl K { const fn n() {} }",
            ),
            ("impl K { pub fn n() {} }", "impl K { fn n() {} }"),
            // No `impl` can hold it.
            ("pub const N: u8 = 1;", "const N: u8 = 1;"),
        ] {
            assert!(constants(base, side).is_empty(), "{base}\n{side}");
        }
    }

    #[test]
    fn any_cut_of_a_constant_is_read() {
        let base = "impl É { pub(crate) const r#É: &str = \"é\"; pub const N: É = É; }";
        let side = base.replace("pub(crate) ", "").replace("pub ", "");
        assert_eq!(constants(base, &side), ["N", "É"]);
        for (i, _) in base.char_indices() {
            constants(&base[..i], &side);
            constants(&base[i..], &side);
        }
        for (i, _) in side.char_indices() {
            constants(base, &side[..i]);
            constants(base, &side[i..]);
        }
    }
}
