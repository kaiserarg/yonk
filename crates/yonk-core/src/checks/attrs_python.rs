//! A Python attribute one side removes while the other adds a use of it.
//! Git merges the two clean, and the use raises `AttributeError` when it
//! runs. The use is one of these (the second and third are bead
//! yonk-1lp83.154, the fourth is yonk-1lp83.339, the fifth is yonk-1lp83.205,
//! the last is yonk-1lp83.400):
//!
//! - `self.x` in the same class or its family in the file (bead yonk-dkrel);
//! - `k.x` in any file of the merge, where `k` is a parameter annotated with
//!   exactly the class: `k: K` ([`Read`]);
//! - `self.x` in a class of another file whose only base is the class
//!   ([`Lost::subclass_read`]);
//! - `k.x` in a function of any file of the merge, where `k = K()` is the only
//!   binding of `k` ([`Lost::instance_read`]);
//! - `patch.object(K, "x")` or `monkeypatch.setattr(K, "x", ..)` in any file of
//!   the merge, where `x` was a class attribute, such as a method
//!   ([`Lost::mock_use`]);
//! - `self.x = ..` in the class, or `k.x = ..` in a function of any file of the
//!   merge after `k = K()` or `k = m.K()`, where `x` was in the `__slots__` of
//!   the class ([`Lost::slot_write`]).
//!
//! Only classes their file fully explains are checked: top level, no base
//! class outside the file, no decorator but `dataclass`, no metaclass,
//! `__getattr__` or `__getattribute__`, and no `__slots__` but for the last
//! kind. The whole family (in-file
//! bases and subclasses) must be like that, in all four versions. An
//! attribute anything may still define is never reported: another method, a
//! relative, a store through another receiver (`obj.x = 1`), a name the file
//! tests with `hasattr`, or any use of `setattr`, `__dict__` and the like.
//! `validate` rejects an entity merge on a finding, so any doubt means none.
//!
//! The second and third kind need more:
//!
//! - The class name has one binding in the reading file: the class itself, or
//!   a top-level `from M import K` that can only mean its file
//!   ([`Lost::is_known_in`]).
//! - The parameter keeps its value, and nothing around the read expects an
//!   `AttributeError` or narrows the type.
//! - No merged file gives a class another name, may set the attribute, or adds
//!   a subclass that could ([`Lost::is_doubtful`]).
//! - The side that removed the attribute has no such read, and the merge lost
//!   none of its reads of that name: one may only have moved
//!   ([`Lost::is_new`]).
//!
//! The fourth kind needs all that, but for the parameter, and:
//!
//! - `k = K(..)` is a statement that surely ran before the read, and until then
//!   `k` is only used as `k.name` ([`created`]).
//! - The class has no base and no decorator, and its `__init__` surely set the
//!   attribute: any other may be missing without the merge.
//! - The side that removed the attribute has no read of that name, but through
//!   `self`, in a file that names the class.
//!
//! In return, a top-level `Z = K` is no doubt if no merged file has the word
//! `Z` again ([`Lost::is_other`]).
//!
//! A mock needs the same of the class name, and of the merged files, but for
//! the calls of [`mock_call`], which only replace what is there. It also needs:
//!
//! - `patch` or `mock` has one binding, its top-level import, and every `patch`
//!   in a file that names the class or the attribute is such a call. A
//!   `monkeypatch` is a parameter.
//! - The call raises where it stands: `patch.object` is a `with` item, a
//!   decorator or `.start()`ed, and nothing around it expects the error or
//!   skips the test ([`Mocks`]).
//! - The side that removed the attribute has no such call
//!   ([`Lost::is_new_mock`]).
//!
//! Still missed for mocks: `m.K`, an alias or a subclass as the target,
//! `mocker`, `patch("a.K.x")` and any file that has one, a patcher started
//! later, imports inside a function, `monkeypatch` in the class's own file, a
//! dataclass field, and an attribute that became `self.x = ..`.
//!
//! A write to a lost slot needs its own conditions:
//!
//! - In all four versions `__slots__` is one literal tuple or list of plain
//!   strings without `"__dict__"`, and the class is at the top level, with no
//!   base but `object`, no decorator, no metaclass and no `__new__`. Base and
//!   the side that writes have the name in it, the other side and the merge
//!   have not, and nothing else in their class body has that name.
//! - `k` is certain as in the fourth kind, and so is `K`, or the `m` of a
//!   top-level `import m` ([`Lost::is_module_home`]).
//! - No merged file has a subclass, or may give the class the attribute or
//!   another meaning ([`Lost::is_slot_doubtful`]).
//! - The side that removed the slot has no such write, nor a read that may be
//!   of it ([`Lost::is_new_slot_write`]).
//!
//! Still missed for slots: a read, a `del` or a `+=` of the lost slot, a `k` at
//! module level, in a closure or that is an annotated parameter, `import p.a`,
//! `__slots__` that are computed, a single string or inherited, a class with
//! subclasses, and any name that a merged file also writes on an unknown
//! object. A subclass in a file the merge did not change is not seen.
//!
//! Still missed for reads: a class under an alias, `k: m.K`, `k: "K"`, a
//! parameter with a default, a re-exported class, an import under
//! `TYPE_CHECKING`, an attribute that `K` itself inherits, and a class with
//! several bases or with `K` as an indirect base. Of new instances: `K().x`,
//! `k = m.K()`, a `k` at module level or read in a closure, one that is bound
//! twice or passed on first, an alias of the class that is used anywhere, class
//! attributes and methods, and attributes that `__init__` may not set. Files
//! the merge did not change are not seen, so neither is a subclass there that
//! sets the attribute.

use super::arity::py_module_paths;
use super::{mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide};
use super::{BASE, MERGED, OURS, THEIRS};
use crate::Language;
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// Decorators that run the function they wrap as written.
const TRUSTED: [&str; 9] = [
    "property",
    "cached_property",
    "setter",
    "getter",
    "deleter",
    "abstractmethod",
    "override",
    "contextmanager",
    "asynccontextmanager",
];

/// Words of a file that may replace a class or its attributes at run time,
/// beside `patch` and those of [`Facts::scan_dynamic`].
const REPLACES: [&str; 2] = ["globals", "sys.modules"];

/// One file's [`Facts`] per version, filled on first use.
type Lazy<'a> = [OnceCell<Option<Facts<'a>>>; 4];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let cache: Vec<Lazy> = files.iter().map(|_| Lazy::default()).collect();
    let facts = |i: usize, v: usize| {
        let f = &files[i];
        cache[i][v]
            .get_or_init(|| Some(Facts::new(&*f.tree(v)?, f.src[v])))
            .as_ref()
    };
    for (i, f) in files.iter().enumerate() {
        let merged_text = f.src[MERGED];
        if f.lang != Language::Python || merged_text == f.src[OURS] || merged_text == f.src[THEIRS]
        {
            continue;
        }
        let Some(merged) = facts(i, MERGED).filter(|m| !m.is_dynamic()) else {
            continue;
        };
        let dangling = merged.dangling_reads();
        if dangling.is_empty() {
            continue;
        }
        let (Some(base), Some(ours), Some(theirs)) =
            (facts(i, BASE), facts(i, OURS), facts(i, THEIRS))
        else {
            continue;
        };
        for (class, attr) in dangling {
            let sides = [
                (MergeSide::Ours, ours, theirs),
                (MergeSide::Theirs, theirs, ours),
            ];
            let Some((side, ..)) = sides
                .into_iter()
                .find(|(_, removing, reading)| removed(class, attr, base, removing, reading))
            else {
                continue;
            };
            let elsewhere = || {
                (0..files.len())
                    .filter(|&j| j != i && files[j].lang == Language::Python)
                    .any(|j| match (facts(j, BASE), facts(j, MERGED)) {
                        (Some(b), Some(m)) => {
                            count(&m.stores, attr) > count(&b.stores, attr)
                                || m.classes.iter().any(|c| c.bases.contains(class))
                        }
                        _ => true,
                    })
            };
            let reported = out.iter().any(|o| {
                o.kind == FindingKind::BrokenReference
                    && o.path.as_deref() == f.path
                    && o.symbol == attr
            });
            if reported || opaque.iter().any(|t| mentions(t, attr)) || elsewhere() {
                continue;
            }
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::BrokenReference,
                symbol: attr.to_string(),
                side: Some(side),
                message: format!(
                    "`self.{attr}` of class `{class}` was removed by {}, but {} added a read \
                     of it that the merge kept",
                    side.name(),
                    side.other().name(),
                ),
            });
        }
    }
    other_receivers(files, opaque, &facts, out);
    slot_writes(files, opaque, &facts, out);
}

/// Report new reads of a removed attribute through a parameter or in a
/// subclass in another file, and new mocks of it. Reads no tree unless the
/// texts show that one side dropped a name and the other added a `.name`, or a
/// `"name"` in a file that may mock.
fn other_receivers<'c, 'a: 'c>(
    files: &[FileAnalysis<'a>],
    opaque: &[&str],
    facts: &impl Fn(usize, usize) -> Option<&'c Facts<'a>>,
    out: &mut Vec<Finding>,
) {
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (x, y) = (side.version(), side.other().version());
        let homes: Vec<usize> = (0..files.len())
            .filter(|&i| {
                let f = &files[i];
                f.lang == Language::Python
                    && f.src[x] != f.src[BASE]
                    && f.src[MERGED] != f.src[y]
                    && (0..4).all(|v| f.tree_ok(v))
            })
            .collect();
        if homes.is_empty() {
            continue;
        }
        // Each `.name` the merge has more of than side `x`, and where.
        let mut gained: HashMap<&str, Vec<usize>> = HashMap::new();
        // The same for each `"name"` that a mock may have.
        let mut mocked: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, f) in files.iter().enumerate() {
            let same = f.src[y] == f.src[BASE] || f.src[MERGED] == f.src[x];
            if f.lang != Language::Python || same {
                continue;
            }
            let more = surplus(f.src[MERGED], f.src[x], |word, dotted| {
                dotted && !word.starts_with("__")
            });
            for word in more {
                gained.entry(word).or_default().push(i);
            }
            if ["patch", "setattr"]
                .iter()
                .any(|w| f.src[MERGED].contains(w))
            {
                for name in surplus_quoted(f.src[MERGED], f.src[x]) {
                    mocked.entry(name).or_default().push(i);
                }
            }
        }
        if gained.is_empty() && mocked.is_empty() {
            continue;
        }
        for home in homes {
            let f = &files[home];
            let dropped = surplus(f.src[BASE], f.src[x], |word, _| {
                gained.contains_key(word) || mocked.contains_key(word)
            });
            for attr in dropped {
                if opaque.iter().any(|t| mentions(t, attr)) {
                    continue;
                }
                let (Some(base), Some(removing), Some(reading), Some(merged)) = (
                    facts(home, BASE),
                    facts(home, x),
                    facts(home, y),
                    facts(home, MERGED).filter(|m| !m.is_dynamic()),
                ) else {
                    break;
                };
                for class in base.classes.iter().filter(|c| c.defines(attr)) {
                    let gone = merged.class(class.name).is_some_and(|c| {
                        let family = merged.family(c);
                        family.plain
                            && !family.names.contains("__new__")
                            && merged.undefined(c, attr)
                    });
                    if !gone || !removed(class.name, attr, base, removing, reading) {
                        continue;
                    }
                    let lost = Lost {
                        files,
                        facts,
                        home,
                        class: class.name,
                        attr,
                        x,
                    };
                    let reported = |out: &[Finding], i: usize| {
                        out.iter()
                            .any(|o| o.path.as_deref() == files[i].path && o.symbol == attr)
                    };
                    for &i in gained.get(attr).into_iter().flatten() {
                        if reported(out, i) {
                            continue;
                        }
                        if let Some(read) = lost.added_read(i) {
                            out.push(lost.finding(side, i, &read));
                        }
                    }
                    // A mock looks at the class, not at an instance.
                    let on_class = class.on_class.contains(attr)
                        && reading
                            .class(class.name)
                            .is_some_and(|c| reading.classes[c].on_class.contains(attr));
                    if !on_class {
                        continue;
                    }
                    for &i in mocked.get(attr).into_iter().flatten() {
                        if reported(out, i) {
                            continue;
                        }
                        if let Some(mock) = lost.mock_use(i) {
                            out.push(lost.mock_finding(side, i, &mock));
                        }
                    }
                }
            }
        }
    }
}

/// Report new writes of a name that the other side removed from `__slots__`.
/// Reads no tree unless the texts show that one side dropped a `"name"` in a
/// file with `__slots__` and the other added a `.name`.
fn slot_writes<'c, 'a: 'c>(
    files: &[FileAnalysis<'a>],
    opaque: &[&str],
    facts: &impl Fn(usize, usize) -> Option<&'c Facts<'a>>,
    out: &mut Vec<Finding>,
) {
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (x, y) = (side.version(), side.other().version());
        for (home, f) in files.iter().enumerate() {
            let may_drop = f.lang == Language::Python
                && f.src[x] != f.src[BASE]
                && f.src[MERGED] != f.src[y]
                && f.src.iter().all(|src| src.contains("__slots__"))
                && (0..4).all(|v| f.tree_ok(v));
            if !may_drop {
                continue;
            }
            let mut dropped = surplus_quoted(f.src[BASE], f.src[x]);
            dropped.retain(|name| !opaque.iter().any(|t| mentions(t, name)));
            if dropped.is_empty() {
                continue;
            }
            // Each of them that the merge has more often as `.name` than side
            // `x`, and where.
            let mut gained: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
            for (i, g) in files.iter().enumerate() {
                let same = g.src[y] == g.src[BASE] || g.src[MERGED] == g.src[x];
                if g.lang != Language::Python || same {
                    continue;
                }
                let more = surplus(g.src[MERGED], g.src[x], |word, dotted| {
                    dotted && dropped.contains(&word)
                });
                for word in more {
                    gained.entry(word).or_default().push(i);
                }
            }
            if gained.is_empty() {
                continue;
            }
            let known = |v: usize| facts(home, v).filter(|facts| !facts.is_dynamic());
            let (Some(base), Some(removing), Some(writing), Some(merged)) =
                (known(BASE), known(x), known(y), known(MERGED))
            else {
                continue;
            };
            for (attr, places) in gained {
                for class in &base.classes {
                    if !lost_slot(class, attr, removing, writing, merged) {
                        continue;
                    }
                    let lost = Lost {
                        files,
                        facts,
                        home,
                        class: class.name,
                        attr,
                        x,
                    };
                    for &i in &places {
                        let reported = out
                            .iter()
                            .any(|o| o.path.as_deref() == files[i].path && o.symbol == attr);
                        if reported {
                            continue;
                        }
                        if let Some(write) = lost.slot_write(i) {
                            out.push(lost.slot_finding(side, i, &write));
                        }
                    }
                }
            }
        }
    }
}

/// Whether the side `removing` took `attr` out of the `__slots__` of `class`,
/// a class of base, and so out of the merge, and nothing in the class body
/// there may stand for it. Not if that side still uses it on `self`.
fn lost_slot(class: &Class, attr: &str, removing: &Facts, writing: &Facts, merged: &Facts) -> bool {
    let (Some(s), Some(t), Some(m)) = (
        removing.class(class.name),
        writing.class(class.name),
        merged.class(class.name),
    ) else {
        return false;
    };
    let (s, t, m) = (
        &removing.classes[s],
        &writing.classes[t],
        &merged.classes[m],
    );
    class.has_slot(attr) == Some(true)
        && t.has_slot(attr) == Some(true)
        && [s, m]
            .iter()
            .all(|c| c.has_slot(attr) == Some(false) && !c.names.contains(attr))
        && !s.own_stores.contains_key(attr)
        && !s.self_attrs.contains(attr)
        && s.passes_no_more_than(class)
}

/// The words `more` has more often than `less`, sorted, of those `wanted`
/// holds for: it gets the word and whether it follows a dot.
fn surplus<'a>(more: &'a str, less: &str, wanted: impl Fn(&str, bool) -> bool) -> Vec<&'a str> {
    let mut counts: BTreeMap<&str, isize> = BTreeMap::new();
    words(more, |word, dotted| {
        if wanted(word, dotted) {
            *counts.entry(word).or_insert(0) += 1;
        }
    });
    let mut fewer: HashMap<&str, isize> = HashMap::new();
    words(less, |word, dotted| {
        if counts.contains_key(word) && wanted(word, dotted) {
            *fewer.entry(word).or_insert(0) += 1;
        }
    });
    counts
        .into_iter()
        .filter(|(word, n)| *n > fewer.get(word).copied().unwrap_or(0))
        .map(|(word, _)| word)
        .collect()
}

/// The names that `more` has in quotes more often than `less`, of those a mock
/// may miss on a class: `mro` comes from `type`, and `__x` is no name that a
/// class body gives.
fn surplus_quoted<'a>(more: &'a str, less: &str) -> Vec<&'a str> {
    let mut extra: BTreeMap<&str, isize> = BTreeMap::new();
    for name in quoted(more).filter(|n| *n != "mro" && !n.starts_with("__")) {
        *extra.entry(name).or_insert(0) += 1;
    }
    for name in quoted(less) {
        if let Some(n) = extra.get_mut(name) {
            *n -= 1;
        }
    }
    extra
        .into_iter()
        .filter(|(_, n)| *n > 0)
        .map(|(name, _)| name)
        .collect()
}

/// Each identifier of `text` right between two quotes, of whatever strings.
fn quoted(text: &str) -> impl Iterator<Item = &str> {
    let mut pieces = text.split(['\'', '"']).skip(1).peekable();
    std::iter::from_fn(move || {
        let piece = pieces.next()?;
        // The last one has no quote after it.
        pieces.peek().map(|_| piece)
    })
    .filter(|piece| {
        !piece.starts_with(|c: char| c.is_numeric())
            && !piece.is_empty()
            && piece.chars().all(|c| c.is_alphanumeric() || c == '_')
    })
}

/// Call `each` on every word of `text`, also in comments and strings, and
/// whether the last character before it that is no white space is a dot.
fn words<'a>(text: &'a str, mut each: impl FnMut(&'a str, bool)) {
    let mut dotted = false;
    let mut start = None;
    for (i, c) in text.char_indices() {
        if c.is_alphanumeric() || c == '_' {
            start.get_or_insert(i);
            continue;
        }
        if let Some(word) = start.take().and_then(|from| text.get(from..i)) {
            each(word, dotted);
            dotted = false;
        }
        if !c.is_whitespace() {
            dotted = c == '.';
        }
    }
    if let Some(word) = start.and_then(|from| text.get(from..)) {
        each(word, dotted);
    }
}

/// `attr` of `class` in `files[home]`, which version `x` removed and the merge
/// no longer has.
struct Lost<'f, 'a, F> {
    files: &'f [FileAnalysis<'a>],
    facts: &'f F,
    home: usize,
    class: &'a str,
    attr: &'a str,
    x: usize,
}

impl<'c, 'a: 'c, F: Fn(usize, usize) -> Option<&'c Facts<'a>>> Lost<'_, 'a, F> {
    /// A read of the attribute in file `i` that the merge broke.
    fn added_read(&self, i: usize) -> Option<Read<'a>> {
        let reads = attr_reads(self.files.get(i)?, MERGED, self.attr)?;
        self.parameter_read(i, &reads)
            .or_else(|| self.subclass_read(i, &reads))
            .or_else(|| self.instance_read(i, &reads))
    }

    /// One through a parameter annotated with the class.
    fn parameter_read(&self, i: usize, reads: &[Read<'a>]) -> Option<Read<'a>> {
        let mut sure = reads
            .iter()
            .filter(|r| r.sure && r.annotation == Some(self.class))
            .peekable();
        sure.peek()?;
        if !self.is_known_in(i, false) || self.is_doubtful(None, false, false) {
            return None;
        }
        sure.find(|r| self.is_new(Some((i, r)), None)).cloned()
    }

    /// One through `self` in a class of another file whose only base is the
    /// class. Nothing in the family of that class there may be unknown but the
    /// base, and each of them must run the `__init__` of its base.
    fn subclass_read(&self, i: usize, reads: &[Read<'a>]) -> Option<Read<'a>> {
        if i == self.home {
            return None;
        }
        let facts = (self.facts)(i, MERGED)?;
        let explained = |c: &Class| {
            c.local
                && c.runs_base_init
                && c.bases.iter().all(|b| {
                    *b == "object"
                        || *b == self.class
                        || (*b != c.name && facts.by_name.contains_key(b))
                })
        };
        for (at, sub) in facts.classes.iter().enumerate() {
            let candidate = sub.reads.contains(self.attr)
                && sub.bases.len() == 1
                && sub.bases.contains(self.class)
                && facts.undefined(at, self.attr)
                && facts
                    .classes
                    .iter()
                    .filter(|c| c.family == sub.family)
                    .all(explained);
            if !candidate {
                continue;
            }
            if !self.is_known_in(i, false) {
                return None;
            }
            if self.is_doubtful(Some((i, sub.name)), false, false)
                || !self.is_new(None, Some((i, sub.name)))
            {
                continue;
            }
            // For the message only: `sub.reads` has settled that there is one.
            let direct = |r: &&Read| r.on_self && matches!(r.place[..], [c, _] if c == sub.name);
            let shown = reads.iter().find(direct).cloned();
            return Some(shown.unwrap_or(Read {
                place: vec![sub.name],
                object: "self",
                annotation: None,
                on_self: true,
                sure: true,
                instance: None,
            }));
        }
        None
    }

    /// One through a variable that surely holds a new instance of the class,
    /// whose `__init__` surely set the attribute before the merge.
    fn instance_read(&self, i: usize, reads: &[Read<'a>]) -> Option<Read<'a>> {
        let mut sure = reads
            .iter()
            .filter(|r| r.instance == Some(self.class))
            .peekable();
        sure.peek()?;
        let reading = if self.x == OURS { THEIRS } else { OURS };
        let explained = [BASE, reading, MERGED].into_iter().all(|v| {
            (self.facts)(self.home, v).is_some_and(|facts| {
                facts
                    .class(self.class)
                    .and_then(|c| facts.classes.get(c))
                    .is_some_and(|c| c.bare && (v == MERGED || c.surely_sets(self.attr)))
            })
        });
        if !explained || !self.is_known_in(i, true) || self.is_doubtful(None, false, true) {
            return None;
        }
        sure.find(|r| self.is_new(Some((i, r)), None)).cloned()
    }

    /// A mock of the attribute in file `i` that the merge broke.
    fn mock_use(&self, i: usize) -> Option<MockUse<'a>> {
        let mocks = Mocks::new(self.files.get(i)?, MERGED)?;
        let mut sure = mocks
            .uses
            .into_iter()
            .filter(|u| u.runs && u.name == self.attr && u.target == self.class)
            .peekable();
        sure.peek()?;
        if !self.is_known_in(i, false) || self.is_doubtful(None, true, false) {
            return None;
        }
        sure.find(|u| self.is_new_mock(i, u))
    }

    /// Whether the merge made `mock`, in file `i`: version `x` surely has no
    /// mock of the attribute on the class, and none in the same place.
    fn is_new_mock(&self, i: usize, mock: &MockUse) -> bool {
        self.files.iter().enumerate().all(|(j, f)| {
            let src = f.src[self.x];
            let mocks = ["patch", "setattr"].iter().any(|w| src.contains(w));
            if f.lang != Language::Python || !mocks || !mentions(src, self.attr) {
                return true;
            }
            Mocks::new(f, self.x).is_some_and(|old| {
                !old.unclear
                    && !old.uses.iter().any(|u| {
                        u.name == self.attr
                            && (mentions(u.target, self.class) || (i == j && u.place == mock.place))
                    })
            })
        })
    }

    /// Whether the name of the class certainly means the class in all of the
    /// merged file `i`. For `created`, see [`Lost::is_other`].
    fn is_known_in(&self, i: usize, created: bool) -> bool {
        let Some(names) = self.files.get(i).and_then(|f| Names::new(f, self.class)) else {
            return false;
        };
        if self.is_other(&names, created) || names.wildcard {
            return false;
        }
        match (names.definitions, names.imports.as_slice()) {
            (1, []) => i == self.home,
            (0, [Some(import)]) => i != self.home && self.is_home(import),
            _ => false,
        }
    }

    /// Whether `names` leave doubt about what the name means or who else has the
    /// class. An alias that nothing uses is none for a read through an instance
    /// `created` from the class itself.
    fn is_other(&self, names: &Names, created: bool) -> bool {
        let is_used = |alias: &String| {
            let mut times = 0;
            for f in self.files.iter().filter(|f| f.lang == Language::Python) {
                words(f.src[MERGED], |word, _| times += usize::from(word == alias));
            }
            times != 1
        };
        names.other
            || (!names.aliases.is_empty() && (!created || names.aliases.iter().any(is_used)))
    }

    /// Whether `import` can only mean the file of the class: not if that
    /// depends on the directory Python runs in, or if another file of the merge
    /// may be meant, even one that is empty or gone.
    fn is_home(&self, import: &Import) -> bool {
        let mut found = None;
        for (i, m) in self.files.iter().enumerate() {
            let Some(path) = m.path.filter(|_| m.lang == Language::Python) else {
                continue;
            };
            let exact = import.paths.iter().any(|p| p == path);
            let below = |p: &String| {
                path.strip_suffix(p.as_str())
                    .is_some_and(|dir| dir.ends_with('/'))
            };
            if !exact && !(import.absolute && import.paths.iter().any(below)) {
                continue;
            }
            if found.replace((i, exact)).is_some() {
                return false;
            }
        }
        found == Some((self.home, true))
    }

    /// Whether some merged file may define the attribute or give the class, or
    /// the subclass `sub` in the file of that index, another meaning. The calls
    /// of [`mock_call`] do so for a read, as they may run around it, but not
    /// for a use that is `mocked` itself, unless they replace the class. For
    /// `created`, see [`Lost::is_other`].
    fn is_doubtful(&self, sub: Option<(usize, &str)>, mocked: bool, created: bool) -> bool {
        self.files.iter().enumerate().any(|(j, f)| {
            let src = f.src[MERGED];
            if f.lang != Language::Python {
                return false;
            }
            let names_attr = mentions(src, self.attr);
            let names_class = mentions(src, self.class);
            let names_sub = sub.filter(|(_, name)| mentions(src, name));
            if !names_attr && !names_class && names_sub.is_none() {
                return false;
            }
            let patches = mentions(src, "patch");
            if !f.tree_ok(MERGED)
                || (patches && !mocked)
                || REPLACES.iter().any(|word| mentions(src, word))
            {
                return true;
            }
            let Some(merged) = (self.facts)(j, MERGED) else {
                return true;
            };
            let stores = count(&merged.stores, self.attr);
            if merged.dynamic
                || (merged.monkeypatched && !mocked)
                || merged.guarded.contains(self.attr)
                || stores > count(&merged.own_stores, self.attr)
            {
                return true;
            }
            let replaced = (patches || merged.monkeypatched)
                && Mocks::new(f, MERGED).map_or(true, |m| {
                    m.unclear || m.uses.iter().any(|u| u.name == self.class)
                });
            if replaced {
                return true;
            }
            let grew = stores > 0
                && src != f.src[BASE]
                && (self.facts)(j, BASE).map_or(true, |b| stores > count(&b.stores, self.attr));
            // The families in the file of a class are known, others are not.
            let unclear = |name: &str, own: usize, bases_matter: bool, created: bool| {
                Names::new(f, name).map_or(true, |n| {
                    self.is_other(&n, created) || (bases_matter && n.is_base && j != own)
                })
            };
            grew || (names_class && unclear(self.class, self.home, sub.is_none(), created))
                || names_sub.is_some_and(|(own, name)| unclear(name, own, true, false))
        })
    }

    /// Whether the merge made the read: `read` in the file of that index, or
    /// those in the subclass `sub`. Not if version `x` alone may have it,
    /// under whatever name or in whatever place.
    fn is_new(&self, read: Option<(usize, &Read)>, sub: Option<(usize, &str)>) -> bool {
        self.files.iter().enumerate().all(|(j, f)| {
            if f.lang != Language::Python {
                return true;
            }
            if let Some((_, name)) =
                sub.filter(|(i, name)| *i == j && mentions(f.src[self.x], name))
            {
                // A new `helper(self)` may set the attribute.
                let (Some(old), Some(base)) = ((self.facts)(j, self.x), (self.facts)(j, BASE))
                else {
                    return false;
                };
                let before = base.class(name).and_then(|c| base.classes.get(c));
                let grew = old.classes.iter().filter(|c| c.name == name).any(|c| {
                    c.bare_self
                        .iter()
                        .any(|(to, n)| *n > before.map_or(0, |b| count(&b.bare_self, to)))
                });
                if grew {
                    return false;
                }
            }
            if !mentions(f.src[self.x], self.attr) {
                return true;
            }
            let (Some(facts), Some(old)) =
                ((self.facts)(j, self.x), attr_reads(f, self.x, self.attr))
            else {
                return false;
            };
            let in_subclass = facts.classes.iter().any(|c| {
                c.self_attrs.contains(self.attr)
                    && (c.bases.contains(self.class) || sub.is_some_and(|(_, name)| c.name == name))
            });
            let on_parameter = old
                .iter()
                .any(|r| r.annotation.is_some_and(|a| mentions(a, self.class)));
            let same = read.is_some_and(|(i, r)| i == j && old.iter().any(|o| o.is_like(r)));
            // Any receiver may be an instance that is broken there already.
            let on_instance = read.is_some_and(|(_, r)| r.instance.is_some())
                && mentions(f.src[self.x], self.class)
                && old.iter().any(|r| !r.on_self);
            if in_subclass || on_parameter || on_instance || same {
                return false;
            }
            if f.src[self.x] == f.src[MERGED] || old.is_empty() {
                return true;
            }
            // A read that is gone may be the new one.
            attr_reads(f, MERGED, self.attr).is_some_and(|new| {
                let times = |all: &[Read], r: &Read| all.iter().filter(|o| o.is_like(r)).count();
                old.iter().all(|r| times(&new, r) >= times(&old, r))
            })
        })
    }

    /// A write of the lost slot in file `i` that the merge broke.
    fn slot_write(&self, i: usize) -> Option<Read<'a>> {
        let on_self = (self.facts)(i, MERGED)
            .filter(|_| i == self.home)
            .and_then(|facts| facts.classes.get(facts.class(self.class)?))
            .and_then(|c| c.writes.get(self.attr))
            .map(|&(method, this)| Read {
                place: vec![self.class, method],
                object: this,
                annotation: None,
                on_self: true,
                sure: false,
                instance: Some(self.class),
            });
        let writes = attr_writes(self.files.get(i)?, MERGED, self.attr)?;
        let mut sure = on_self
            .into_iter()
            .chain(writes.into_iter().filter(|w| self.is_on_new_instance(i, w)))
            .peekable();
        sure.peek()?;
        if self.is_slot_doubtful() {
            return None;
        }
        sure.find(|w| self.is_new_slot_write(i, w))
    }

    /// Whether the receiver of `write`, in the merged file `i`, surely is a new
    /// instance of the class: `K()` or `m.K()`.
    fn is_on_new_instance(&self, i: usize, write: &Read) -> bool {
        write
            .instance
            .is_some_and(|made| match made.split_once('.') {
                None => made == self.class && self.is_known_in(i, true),
                Some((module, class)) => class == self.class && self.is_module_home(i, module),
            })
    }

    /// Whether `module` certainly means the file of the class in all of the
    /// merged file `i`: a top-level `import M` or `import M as module` binds
    /// it, and nothing else may.
    fn is_module_home(&self, i: usize, module: &str) -> bool {
        let Some(f) = self.files.get(i).filter(|f| f.tree_ok(MERGED)) else {
            return false;
        };
        let (Some(tree), Some(path)) = (f.tree(MERGED), f.path) else {
            return false;
        };
        let src = f.src[MERGED];
        let mut imports = Vec::new();
        let mut other = i == self.home;
        walk(&tree, |node| {
            other |= node.kind() == "wildcard_import";
            if node.kind() != "identifier" || text(node, src) != module {
                return;
            }
            let Some(parent) = node.parent() else {
                other = true;
                return;
            };
            match parent.kind() {
                "attribute" => {}
                "keyword_argument" if parent.child_by_field_name("name") == Some(node) => {}
                _ => match imported_module(node) {
                    Some(from) => imports.push(py_module_paths(from, path, src)),
                    None => other = true,
                },
            }
        });
        match imports.as_mut_slice() {
            [paths] if !other => paths.take().is_some_and(|paths| {
                self.is_home(&Import {
                    paths,
                    absolute: true,
                })
            }),
            _ => false,
        }
    }

    /// Whether some merged file may give the class the attribute, a subclass
    /// or another meaning. A write that surely is on a new instance does not,
    /// and neither does one on the `self` of any class.
    fn is_slot_doubtful(&self) -> bool {
        self.files.iter().enumerate().any(|(j, f)| {
            let src = f.src[MERGED];
            if f.lang != Language::Python
                || (!mentions(src, self.attr) && !mentions(src, self.class))
            {
                return false;
            }
            if !f.tree_ok(MERGED)
                || mentions(src, "patch")
                || REPLACES.iter().any(|word| mentions(src, word))
            {
                return true;
            }
            let (Some(merged), Some(names), Some(writes)) = (
                (self.facts)(j, MERGED),
                Names::new(f, self.class),
                attr_writes(f, MERGED, self.attr),
            ) else {
                return true;
            };
            if merged.is_dynamic()
                || merged.guarded.contains(self.attr)
                || merged.guarded.contains(self.class)
                || names.is_base
                || self.is_other(&names, true)
            {
                return true;
            }
            let unknown = count(&merged.stores, self.attr)
                .saturating_sub(count(&merged.own_stores, self.attr));
            unknown > 0
                && unknown
                    > writes
                        .iter()
                        .filter(|w| self.is_on_new_instance(j, w))
                        .count()
        })
    }

    /// Whether the merge made `write`, in file `i`: version `x` has no write of
    /// that name but on the `self` of another class, and no read that may be of
    /// the lost slot.
    fn is_new_slot_write(&self, i: usize, write: &Read) -> bool {
        let written = self.files.iter().enumerate().any(|(j, f)| {
            f.lang == Language::Python
                && mentions(f.src[self.x], self.attr)
                && (self.facts)(j, self.x).map_or(true, |old| {
                    count(&old.stores, self.attr) > count(&old.own_stores, self.attr)
                })
        });
        !written && self.is_new(Some((i, write)), None)
    }

    fn slot_finding(&self, side: MergeSide, i: usize, write: &Read) -> Finding {
        let path = |i: usize| self.files.get(i).and_then(|f| f.path);
        let (attr, class) = (self.attr, self.class);
        let home = path(self.home).map_or(String::new(), |p| format!(" ({p})"));
        Finding {
            path: path(i).map(str::to_string),
            kind: FindingKind::BrokenReference,
            symbol: attr.to_string(),
            side: Some(side),
            message: format!(
                "{} removed `{attr}` from `__slots__` of class `{class}`{home}, but {} added a \
                 write `{}.{attr}` in `{}` that the merge kept",
                side.name(),
                side.other().name(),
                write.object,
                write.place.join("."),
            ),
        }
    }

    fn finding(&self, side: MergeSide, i: usize, read: &Read) -> Finding {
        let path = |i: usize| self.files.get(i).and_then(|f| f.path);
        let (attr, class) = (self.attr, self.class);
        let home = path(self.home).map_or(String::new(), |p| format!(" ({p})"));
        Finding {
            path: path(i).map(str::to_string),
            kind: FindingKind::BrokenReference,
            symbol: attr.to_string(),
            side: Some(side),
            message: format!(
                "{} removed `self.{attr}` of class `{class}`{home}, but {} added a read \
                 `{}.{attr}` in `{}` that the merge kept",
                side.name(),
                side.other().name(),
                read.object,
                read.place.join("."),
            ),
        }
    }

    fn mock_finding(&self, side: MergeSide, i: usize, mock: &MockUse) -> Finding {
        let path = |i: usize| self.files.get(i).and_then(|f| f.path);
        let (attr, class) = (self.attr, self.class);
        let home = path(self.home).map_or(String::new(), |p| format!(" ({p})"));
        let place = match mock.place.as_slice() {
            [] => "at the top level".to_string(),
            place => format!("in `{}`", place.join(".")),
        };
        Finding {
            path: path(i).map(str::to_string),
            kind: FindingKind::BrokenReference,
            symbol: attr.to_string(),
            side: Some(side),
            message: format!(
                "{} removed `{attr}` of class `{class}`{home}, but {} added \
                 `{}({class}, \"{attr}\")` {place} that the merge kept",
                side.name(),
                side.other().name(),
                mock.call,
            ),
        }
    }
}

/// The parts of a [`mock_call`].
struct MockCall<'t, 'a> {
    /// The text of the called function.
    function: &'a str,
    target: Node<'t>,
    /// The attribute it replaces.
    name: &'a str,
}

/// `call` as a `patch.object(target, "name", ..)`, `mock.patch.object(..)` or
/// `monkeypatch.setattr(target, "name", value)` that raises if the target has
/// no such attribute. `None` for any other call, and for one that may create
/// the attribute.
fn mock_call<'t, 'a>(call: Node<'t>, src: &'a str) -> Option<MockCall<'t, 'a>> {
    if call.kind() != "call" {
        return None;
    }
    let function = field_text(call, "function", src);
    let monkeypatch = match function {
        "patch.object" | "mock.patch.object" => false,
        "monkeypatch.setattr" => true,
        _ => return None,
    };
    let arguments = call
        .child_by_field_name("arguments")
        .filter(|a| a.kind() == "argument_list")?;
    let mut positional = Vec::new();
    let mut value = false;
    for argument in children(arguments) {
        match argument.kind() {
            "comment" => {}
            "list_splat" | "dictionary_splat" => return None,
            "keyword_argument" => match field_text(argument, "name", src) {
                "value" if monkeypatch => value = true,
                "create" | "target" | "attribute" => return None,
                _ if monkeypatch => return None,
                _ => {}
            },
            _ => positional.push(argument),
        }
    }
    // The next one would be `raising`, or `spec` and `create`.
    let full = positional.len() + usize::from(value);
    if full > 3 || (monkeypatch && full != 3) {
        return None;
    }
    let [target, name, ..] = positional[..] else {
        return None;
    };
    Some(MockCall {
        function,
        target,
        name: plain_string(name, src)?,
    })
}

/// One [`mock_call`] of a file.
struct MockUse<'a> {
    /// The names of the classes and functions around it, outermost first, and
    /// of the one it decorates.
    place: Vec<&'a str>,
    /// The text of the object whose attribute it replaces.
    target: &'a str,
    name: &'a str,
    /// The text of the called function.
    call: &'a str,
    /// It raises where it stands if the attribute is missing, and nothing
    /// there expects that.
    runs: bool,
}

/// What one version of a file mocks.
#[derive(Default)]
struct Mocks<'a> {
    uses: Vec<MockUse<'a>>,
    /// The file may replace something else, or its `patch`, `mock` or
    /// `monkeypatch` may be another one.
    unclear: bool,
}

impl<'a> Mocks<'a> {
    /// `None` if version `v` of `f` can't be read.
    fn new(f: &FileAnalysis<'a>, v: usize) -> Option<Self> {
        if !f.tree_ok(v) {
            return None;
        }
        let src = f.src[v];
        let tree = f.tree(v)?;
        let mut mocks = Mocks::default();
        // Of `patch`, `mock` and `monkeypatch`: those imported from where they
        // should be, and those bound in any other way but as a parameter.
        let mut imported: HashSet<&str> = HashSet::new();
        let mut bound: HashSet<&str> = HashSet::new();
        // What is in the function of each call: the walk gets there later.
        let mut known: HashSet<usize> = HashSet::new();
        walk(&tree, |node| {
            bindings(node, |leaf| {
                let name = text(leaf, src);
                if !matches!(name, "mock" | "monkeypatch") {
                    return;
                }
                if is_mock_import(leaf, src) {
                    imported.insert(name);
                } else if !is_module_name(leaf) {
                    bound.insert(name);
                }
            });
            match node.kind() {
                "function_definition" | "class_definition" => {
                    let name = field_text(node, "name", src);
                    if matches!(name, "mock" | "monkeypatch") {
                        bound.insert(name);
                    }
                }
                // `pytestmark = pytest.mark.skip`
                "assignment" if field_text(node, "left", src) == "pytestmark" => {
                    mocks.unclear |= may_skip(text(node, src));
                }
                "call" => {
                    let Some(call) = mock_call(node, src) else {
                        return;
                    };
                    if let Some(function) = node.child_by_field_name("function") {
                        visit(function, |n| {
                            known.insert(n.id());
                            true
                        });
                    }
                    mocks.uses.push(MockUse::new(node, &call, src));
                }
                "identifier" if text(node, src) == "patch" && !known.contains(&node.id()) => {
                    if is_mock_import(node, src) {
                        imported.insert("patch");
                    } else {
                        mocks.unclear = true;
                    }
                }
                // `monkeypatch.setattr("a.K.x", ..)`, or a plain `setattr`.
                "identifier" if text(node, src) == "setattr" => {
                    mocks.unclear |= !known.contains(&node.id());
                }
                _ => {}
            }
        });
        mocks.unclear |= mocks.uses.iter().any(|u| {
            let root = u.call.split('.').next().unwrap_or("");
            bound.contains(root) || (root != "monkeypatch" && !imported.contains(root))
        });
        Some(mocks)
    }
}

impl<'a> MockUse<'a> {
    fn new(node: Node, call: &MockCall<'_, 'a>, src: &'a str) -> Self {
        let monkeypatch = call.function == "monkeypatch.setattr";
        let mut place = Vec::new();
        let mut runs = monkeypatch || is_started(node, src);
        // A `monkeypatch` that is no parameter is an unknown one.
        let mut given = !monkeypatch;
        let mut at = node;
        while let Some(parent) = at.parent() {
            match parent.kind() {
                "lambda" => runs = false,
                "try_statement" => {
                    runs &= !children(parent)
                        .iter()
                        .any(|c| c.kind().starts_with("except"));
                }
                "with_statement" => {
                    runs &= !children(parent).iter().any(|c| {
                        let clause = text(*c, src).to_lowercase();
                        c.kind() == "with_clause"
                            && (clause.contains("suppress") || clause.contains("raises"))
                    });
                }
                "class_definition" => place.push(field_text(parent, "name", src)),
                "function_definition" => {
                    place.push(field_text(parent, "name", src));
                    given |= monkeypatch && has_parameter(parent, "monkeypatch", src);
                    let body = text(parent, src);
                    runs &= !has_parameter(parent, "mock", src)
                        && !mentions(body, "AttributeError")
                        && !["skip(", "skipTest(", "xfail("]
                            .iter()
                            .any(|w| body.contains(w));
                }
                "decorated_definition" => {
                    let definition = parent.child_by_field_name("definition");
                    if let Some(definition) = definition.filter(|d| *d != at) {
                        place.push(field_text(definition, "name", src));
                        runs &= definition.kind() == "function_definition"
                            || has_test_method(definition, src);
                    }
                    runs &= !mentions(text(parent, src), "AttributeError")
                        && !children(parent)
                            .iter()
                            .any(|d| d.kind() == "decorator" && may_skip(text(*d, src)));
                }
                _ => {}
            }
            at = parent;
        }
        place.reverse();
        MockUse {
            place,
            target: text(call.target, src),
            name: call.name,
            call: call.function,
            runs: runs && given,
        }
    }
}

/// Whether the patcher that `call` makes is entered on the spot: as a `with`
/// item, as a decorator or by `.start()`.
fn is_started(call: Node, src: &str) -> bool {
    let mut at = call;
    while let Some(parent) = at.parent() {
        match parent.kind() {
            "with_item" | "decorator" => return true,
            "as_pattern" | "tuple" | "parenthesized_expression" => at = parent,
            "attribute" => {
                return field_text(parent, "attribute", src) == "start"
                    && parent.parent().is_some_and(|p| {
                        p.kind() == "call" && p.child_by_field_name("function") == Some(parent)
                    });
            }
            _ => return false,
        }
    }
    false
}

/// Whether a decorator or mark may keep a test from running or let it fail.
fn may_skip(mark: &str) -> bool {
    ["skip", "xfail", "expectedFailure", "raises"]
        .iter()
        .any(|w| mark.contains(w))
}

/// Whether `class` has a method that a patcher on the class wraps.
fn has_test_method(class: Node, src: &str) -> bool {
    let mut found = false;
    if let Some(body) = class.child_by_field_name("body") {
        visit(body, |n| {
            let function = n.kind() == "function_definition";
            found |= function && field_text(n, "name", src).starts_with("test");
            !function && n.kind() != "class_definition"
        });
    }
    found
}

/// Whether `name` is the `patch` of a top-level `from unittest.mock import
/// patch`, or the `mock` of `from unittest import mock` or `import mock`; both
/// also from the `mock` package.
fn is_mock_import(name: Node, src: &str) -> bool {
    let Some(dotted) = name.parent().filter(|p| p.kind() == "dotted_name") else {
        return false;
    };
    let Some(statement) = dotted.parent().filter(|s| is_top_level(*s)) else {
        return false;
    };
    let module = statement.child_by_field_name("module_name");
    if dotted.named_child_count() != 1 || module == Some(dotted) {
        return false;
    }
    let from = module.map_or("", |m| text(m, src));
    match (statement.kind(), text(name, src)) {
        ("import_from_statement", "patch") => matches!(from, "unittest.mock" | "mock"),
        ("import_from_statement", "mock") => from == "unittest",
        ("import_statement", "mock") => true,
        _ => false,
    }
}

/// Whether `name` is the `M` of a `from M import ..`, which binds nothing.
fn is_module_name(name: Node) -> bool {
    name.parent().is_some_and(|dotted| {
        dotted
            .parent()
            .is_some_and(|s| s.child_by_field_name("module_name") == Some(dotted))
    })
}

/// A `.attr` that is no store, whatever the receiver; for [`attr_writes`], one
/// that is given a value.
#[derive(Clone)]
struct Read<'a> {
    /// The names of the classes and functions around it, outermost first.
    place: Vec<&'a str>,
    /// The text of the receiver.
    object: &'a str,
    /// The annotation of the parameter that the receiver names.
    annotation: Option<&'a str>,
    /// The receiver is the first parameter of the function around it.
    on_self: bool,
    /// The receiver is a parameter of the function around it, with an
    /// annotation and no default, that keeps its value there, and the read
    /// raises if that value has no such attribute.
    sure: bool,
    /// The class that the receiver surely is a new instance of ([`created`]),
    /// if the read raises when that has no such attribute.
    instance: Option<&'a str>,
}

impl<'a> Read<'a> {
    fn new(node: Node, object: Node, src: &'a str) -> Self {
        let mut read = Read {
            place: Vec::new(),
            object: text(object, src),
            annotation: None,
            on_self: false,
            sure: false,
            instance: None,
        };
        // Whether the innermost function, or a lambda or class, is passed.
        let mut settled = false;
        let mut guarded = false;
        let mut at = node;
        while let Some(parent) = at.parent() {
            match parent.kind() {
                "lambda" => settled = true,
                "class_definition" => {
                    settled = true;
                    read.place.push(field_text(parent, "name", src));
                }
                "try_statement" => {
                    guarded |= children(parent)
                        .iter()
                        .any(|c| c.kind().starts_with("except"));
                }
                "with_statement" => {
                    guarded |= children(parent).iter().any(|c| {
                        let clause = text(*c, src).to_lowercase();
                        c.kind() == "with_clause"
                            && (clause.contains("suppress") || clause.contains("raises"))
                    });
                }
                "function_definition" => {
                    read.place.push(field_text(parent, "name", src));
                    // Not a default value, which runs outside the function.
                    if parent.child_by_field_name("body") == Some(at) {
                        let parameter = parameter(parent, read.object, src);
                        if read.annotation.is_none() {
                            read.annotation = parameter
                                .and_then(|p| p.child_by_field_name("type"))
                                .map(|t| text(t, src));
                        }
                        if !settled {
                            read.on_self = first_parameter(parent, src) == Some(read.object);
                            read.sure = !guarded
                                && object.kind() == "identifier"
                                && parameter.is_some_and(|p| {
                                    p.kind() == "typed_parameter" && is_kept(parent, p, src)
                                })
                                && runs_as_written(parent, src);
                            if !guarded
                                && !has_parameter(parent, read.object, src)
                                && runs_as_written(parent, src)
                            {
                                read.instance = created(parent, node, object, src);
                            }
                        }
                        settled = true;
                    }
                }
                _ => {}
            }
            at = parent;
        }
        read.place.reverse();
        read
    }

    fn is_like(&self, other: &Read) -> bool {
        self.place == other.place && self.object == other.object
    }
}

/// Each read of `.attr` in version `v` of `f`; `None` if it can't be read.
fn attr_reads<'a>(f: &FileAnalysis<'a>, v: usize, attr: &str) -> Option<Vec<Read<'a>>> {
    let src = f.src[v];
    let mut found = Vec::new();
    if !mentions(src, attr) {
        return Some(found);
    }
    if !f.tree_ok(v) {
        return None;
    }
    let tree = f.tree(v)?;
    let mut targets = HashSet::new();
    walk(&tree, |node| {
        // A statement comes before the targets in it.
        bindings(node, |leaf| {
            if leaf.kind() == "attribute" {
                targets.insert(leaf.id());
            }
        });
        let object = match node.kind() {
            "attribute"
                if field_text(node, "attribute", src) == attr && !targets.contains(&node.id()) =>
            {
                node.child_by_field_name("object")
            }
            // `case k.b:` compares with the attribute.
            "dotted_name" if !node.parent().is_some_and(|p| p.kind().contains("import")) => {
                let parts = children(node);
                let named = parts.iter().skip(1).any(|p| text(*p, src) == attr);
                parts.first().copied().filter(|_| named)
            }
            _ => None,
        };
        if let Some(object) = object {
            found.push(Read::new(node, object, src));
        }
    });
    Some(found)
}

/// Each `.attr` in version `v` of `f` that is given a value; `None` if the file
/// can't be read, or may have one that the grammar takes for something else.
fn attr_writes<'a>(f: &FileAnalysis<'a>, v: usize, attr: &str) -> Option<Vec<Read<'a>>> {
    let src = f.src[v];
    let mut found = Vec::new();
    if !mentions(src, attr) {
        return Some(found);
    }
    if !f.tree_ok(v) {
        return None;
    }
    let tree = f.tree(v)?;
    let mut seen = HashSet::new();
    let mut clear = true;
    walk(&tree, |node| {
        match node.kind() {
            // `type(self).b = 1` is read as one.
            "type_alias_statement" => clear &= !mentions(text(node, src), attr),
            "delete_statement" => return,
            "assignment" if node.child_by_field_name("right").is_none() => return,
            _ => {}
        }
        bindings(node, |leaf| {
            let named = leaf.kind() == "attribute" && field_text(leaf, "attribute", src) == attr;
            if !named || !seen.insert(leaf.id()) {
                return;
            }
            if let Some(object) = leaf.child_by_field_name("object") {
                found.push(Read::new(leaf, object, src));
            }
        });
    });
    clear.then_some(found)
}

/// The parameter of `function` called `name`.
fn parameter<'t>(function: Node<'t>, name: &str, src: &str) -> Option<Node<'t>> {
    children(function.child_by_field_name("parameters")?)
        .into_iter()
        .find(|p| parameter_name(*p, src) == Some(name))
}

/// The `K` or `m.K` of a statement `k = K(..)` or `k = m.K(..)` that surely ran
/// before `read`, a read or write of an attribute of `object` directly in
/// `function`, if `object` is that `k`.
/// `None` if anything else binds `k`, or may have got it before the read.
fn created<'a>(function: Node, read: Node, object: Node, src: &'a str) -> Option<&'a str> {
    if object.kind() != "identifier" {
        return None;
    }
    let name = text(object, src);
    // Where the statement of the read ends, and whether it may run again.
    let mut end = None;
    let mut looped = false;
    let mut at = read;
    let (binds, class) = loop {
        let parent = at.parent().filter(|_| at != function)?;
        match parent.kind() {
            "block" => {
                end.get_or_insert(at.end_byte());
                let made = children(parent)
                    .into_iter()
                    .take_while(|s| s.end_byte() <= at.start_byte())
                    .find_map(|s| creation(s, name, src));
                if let Some(made) = made {
                    break made;
                }
            }
            "for_statement"
            | "while_statement"
            | "list_comprehension"
            | "set_comprehension"
            | "dictionary_comprehension"
            | "generator_expression" => looped = true,
            _ => {}
        }
        at = parent;
    };
    let end = end?;
    let mut kept = true;
    visit(function, |n| {
        let other = n.id() != binds.id() && n.id() != object.id();
        if n.kind() == "identifier" && other && text(n, src) == name {
            let after = !looped && n.start_byte() >= end;
            kept &= n.parent().is_some_and(|p| match p.kind() {
                "attribute" => true,
                "keyword_argument" => after || p.child_by_field_name("name") == Some(n),
                "return_statement" | "argument_list" => after,
                _ => false,
            });
        }
        kept
    });
    kept.then_some(class)
}

/// The `name` and the `K` of `statement` if it is `name = K(..)`, or the `m.K`
/// of `name = m.K(..)`.
fn creation<'t, 'a>(statement: Node<'t>, name: &str, src: &'a str) -> Option<(Node<'t>, &'a str)> {
    if statement.kind() != "expression_statement" {
        return None;
    }
    let assignment = statement
        .named_child(0)
        .filter(|a| a.kind() == "assignment")?;
    let left = assignment
        .child_by_field_name("left")
        .filter(|l| l.kind() == "identifier" && text(*l, src) == name)?;
    let class = assignment
        .child_by_field_name("right")
        .filter(|r| r.kind() == "call")?
        .child_by_field_name("function")
        .filter(|f| match f.kind() {
            "attribute" => f
                .child_by_field_name("object")
                .is_some_and(|o| o.kind() == "identifier"),
            kind => kind == "identifier",
        })?;
    Some((left, text(class, src)))
}

/// Whether nothing in `function` binds `parameter`, a `typed_parameter`,
/// again, gives it another name or asks for its type.
fn is_kept(function: Node, parameter: Node, src: &str) -> bool {
    let Some(binds) = parameter.named_child(0) else {
        return false;
    };
    let name = text(binds, src);
    let mut kept = true;
    visit(function, |n| {
        if n.kind() == "identifier" && n.id() != binds.id() && text(n, src) == name {
            kept &= n.parent().is_some_and(|p| match p.kind() {
                "attribute" => true,
                "argument_list" => is_argument_of_other_than(p, &["isinstance", "type"], src),
                "keyword_argument" => p
                    .parent()
                    .is_some_and(|p| is_argument_of_other_than(p, &[], src)),
                _ => false,
            });
        }
        kept
    });
    kept
}

/// Whether `arguments` are those of a call of none of `functions`.
fn is_argument_of_other_than(arguments: Node, functions: &[&str], src: &str) -> bool {
    arguments.parent().is_some_and(|call| {
        call.kind() == "call" && !functions.contains(&field_text(call, "function", src))
    })
}

/// Whether `function` has no decorator that may change what it does or gets,
/// and does not name the error of a missing attribute.
fn runs_as_written(function: Node, src: &str) -> bool {
    let decorated = function
        .parent()
        .filter(|p| p.kind() == "decorated_definition");
    let trusted = decorated.map_or(true, |p| {
        decorators(p).into_iter().all(|d| {
            let name = last_part(d, src);
            TRUSTED.contains(&name) || matches!(name, "staticmethod" | "classmethod")
        })
    });
    trusted && !mentions(text(function, src), "AttributeError")
}

/// Where a `from M import name` may lead.
struct Import {
    paths: Vec<String>,
    /// `M` has no leading dot.
    absolute: bool,
}

/// What a merged file does with the name of a class.
#[derive(Default)]
struct Names {
    /// Classes of that name at the top level.
    definitions: usize,
    /// Each import without an alias; `None` for one below the top level or of
    /// an unknown module.
    imports: Vec<Option<Import>>,
    /// Some class has it as a base.
    is_base: bool,
    /// It may be bound, replaced or given another name, but for `aliases`.
    other: bool,
    /// Each `Z` of a top-level `Z = K`.
    aliases: Vec<String>,
    /// The file has a `from M import *`.
    wildcard: bool,
}

impl Names {
    /// `None` if the merged `f` can't be read.
    fn new(f: &FileAnalysis, name: &str) -> Option<Self> {
        if !f.tree_ok(MERGED) {
            return None;
        }
        let src = f.src[MERGED];
        let tree = f.tree(MERGED)?;
        let mut names = Names::default();
        walk(&tree, |node| {
            names.wildcard |= node.kind() == "wildcard_import";
            // `K.__init__ = f`
            bindings(node, |leaf| {
                names.other |=
                    leaf.kind() == "attribute" && field_text(leaf, "object", src) == name;
            });
            if node.kind() == "identifier" && text(node, src) == name {
                names.add(node, f.path, src);
            }
        });
        Some(names)
    }

    /// Note what `node`, an identifier spelled like the class, does, also in
    /// `m.K`.
    fn add(&mut self, node: Node, path: Option<&str>, src: &str) {
        let Some(parent) = node.parent() else {
            self.other = true;
            return;
        };
        let mut at = node;
        match parent.kind() {
            "class_definition" => {
                self.definitions += 1;
                self.other |= !is_top_level(parent);
                return;
            }
            "dotted_name" => {
                let statement = parent
                    .parent()
                    .filter(|s| s.kind() == "import_from_statement");
                let module = statement
                    .and_then(|s| s.child_by_field_name("module_name"))
                    .filter(|m| *m != parent);
                let (Some(statement), Some(module)) = (statement, module) else {
                    self.other = true;
                    return;
                };
                let paths = path
                    .filter(|_| is_top_level(statement))
                    .and_then(|path| py_module_paths(module, path, src));
                self.imports.push(paths.map(|paths| Import {
                    paths,
                    absolute: module.kind() == "dotted_name",
                }));
                return;
            }
            // Its own attributes; a store is noted above.
            "attribute" if parent.child_by_field_name("object") == Some(node) => return,
            "attribute" => at = parent,
            _ => {}
        }
        let Some(user) = at.parent() else {
            self.other = true;
            return;
        };
        match user.kind() {
            "call" if user.child_by_field_name("function") == Some(at) => {}
            "argument_list" => match user.parent() {
                Some(class) if class.kind() == "class_definition" => self.is_base = true,
                Some(call) if field_text(call, "function", src) == "isinstance" => {}
                // It replaces an attribute, which `Lost::is_doubtful` minds.
                Some(call) if mock_call(call, src).is_some_and(|m| m.target == node) => {}
                _ => self.other = true,
            },
            _ => match alias(at, src).filter(|_| at == node) {
                Some(alias) => self.aliases.push(alias.to_string()),
                None => self.other |= !is_annotation(at),
            },
        }
    }
}

/// The `Z` of a top-level `Z = K`, where `value` is the `K`.
fn alias<'a>(value: Node, src: &'a str) -> Option<&'a str> {
    let assignment = value.parent().filter(|p| {
        p.kind() == "assignment"
            && p.child_by_field_name("right") == Some(value)
            && p.child_by_field_name("type").is_none()
    })?;
    assignment
        .parent()
        .filter(|s| s.kind() == "expression_statement" && is_top_level(*s))?;
    let left = assignment.child_by_field_name("left")?;
    (left.kind() == "identifier").then(|| text(left, src))
}

/// The `M` of a top-level `import M` or `import M as name` that binds `name`,
/// where `M` has no dots.
fn imported_module(name: Node) -> Option<Node> {
    let dotted = name
        .parent()
        .filter(|p| p.kind() == "dotted_name" && p.named_child_count() == 1);
    let (module, statement) = match dotted {
        Some(module) => (module, module.parent()?),
        None => {
            let import = name.parent().filter(|p| {
                p.kind() == "aliased_import" && p.child_by_field_name("alias") == Some(name)
            })?;
            let module = import
                .child_by_field_name("name")
                .filter(|m| m.named_child_count() == 1)?;
            (module, import.parent()?)
        }
    };
    (statement.kind() == "import_statement" && is_top_level(statement)).then_some(module)
}

/// Whether `definition`, maybe decorated, or another statement is one of the
/// module itself.
fn is_top_level(statement: Node) -> bool {
    let parent = match statement.parent() {
        Some(p) if p.kind() == "decorated_definition" => p.parent(),
        p => p,
    };
    parent.is_some_and(|p| p.kind() == "module")
}

/// Whether `node` is an annotation or a part of one: `K`, `K | None`,
/// `list[K]`.
fn is_annotation(node: Node) -> bool {
    let mut at = node;
    while let Some(parent) = at.parent() {
        match parent.kind() {
            "type" | "union_type" | "generic_type" | "type_parameter" | "subscript"
            | "binary_operator" | "list" | "tuple" => at = parent,
            "typed_parameter" | "typed_default_parameter" | "assignment" => {
                return parent.child_by_field_name("type") == Some(at);
            }
            // Not `def g[K]`, which binds the name.
            "function_definition" => {
                return parent.child_by_field_name("return_type") == Some(at);
            }
            _ => return false,
        }
    }
    false
}

/// Whether the merge broke `self.attr` of `class` because the side
/// `removing` took its last definition away: base and the other side
/// (`reading`) define it, and `removing` neither defines nor uses it.
fn removed(class: &str, attr: &str, base: &Facts, removing: &Facts, reading: &Facts) -> bool {
    let known = |f: &Facts| -> Option<usize> {
        let c = f.class(class)?;
        (!f.is_dynamic() && f.family(c).plain).then_some(c)
    };
    let (Some(b), Some(s), Some(t)) = (known(base), known(removing), known(reading)) else {
        return false;
    };
    let (b, s_class, t) = (&base.classes[b], &removing.classes[s], &reading.classes[t]);
    b.defines(attr)
        && t.defines(attr)
        && removing.undefined(s, attr)
        && !s_class.self_attrs.contains(attr)
        && s_class.passes_no_more_than(b)
}

fn count(map: &HashMap<&str, usize>, name: &str) -> usize {
    map.get(name).copied().unwrap_or(0)
}

/// What one version of a file says about its classes and attributes.
struct Facts<'a> {
    classes: Vec<Class<'a>>,
    /// The first class of each name.
    by_name: HashMap<&'a str, usize>,
    /// Classes connected through in-file bases, both ways. Built once: a
    /// file may hold hundreds of related classes.
    families: Vec<Family<'a>>,
    /// Attribute stores by attribute name, whatever the receiver.
    stores: HashMap<&'a str, usize>,
    /// Those of them that are in some class's `own_stores`.
    own_stores: HashMap<&'a str, usize>,
    /// Names tested or read by string: `hasattr(x, 'name')`.
    guarded: HashSet<&'a str>,
    /// The file may set attributes by computed name.
    dynamic: bool,
    /// The file has a `monkeypatch.setattr` that [`mock_call`] knows, which
    /// sets an attribute for a while.
    monkeypatched: bool,
}

struct Family<'a> {
    /// Every member is plain.
    plain: bool,
    /// Whatever a member may define: its `names` and `own_stores`.
    names: HashSet<&'a str>,
}

#[derive(Default)]
struct Class<'a> {
    name: &'a str,
    /// Its index in [`Facts::families`].
    family: usize,
    /// Every identifier directly in the class body (of a nested definition,
    /// only its name): whatever may be a class attribute.
    names: HashSet<&'a str>,
    /// The names among them that surely are class attributes.
    attrs: HashSet<&'a str>,
    /// Those of them that the class itself has, not only its instances: a
    /// field of a dataclass may be neither.
    on_class: HashSet<&'a str>,
    /// `self.x` targets in its methods, by name: whatever may define `x`.
    own_stores: HashMap<&'a str, usize>,
    /// The names among them that are given a value: `self.x: int` and
    /// `del self.x` alone define nothing.
    assigned: HashSet<&'a str>,
    /// Every other `self.x` in its methods.
    self_attrs: HashSet<&'a str>,
    /// Those of them that surely raise when `x` is undefined.
    reads: BTreeSet<&'a str>,
    /// Uses of `self` on its own, by what it is passed to.
    bare_self: HashMap<&'a str, usize>,
    /// Every identifier among the base classes.
    bases: HashSet<&'a str>,
    /// Nothing about the class itself is unknown, and its bases are in the
    /// file.
    plain: bool,
    /// `plain`, but the bases may be any names.
    local: bool,
    /// Creating one surely runs the `__init__` of its base first: it has no
    /// decorator and no `__new__`, and its own `__init__`, if any, starts with
    /// `super().__init__(..)`.
    runs_base_init: bool,
    /// It has no decorator and no base, not even `object`.
    bare: bool,
    /// The `self.x` that every run of its only `__init__` gives a value.
    init_sets: HashSet<&'a str>,
    /// `self.x` targets that get no value: `del self.x` and `self.x: int`.
    unset: HashSet<&'a str>,
    /// The names in its `__slots__`, if only they can be set on an instance
    /// ([`literal_slots`]).
    slots: Option<Vec<&'a str>>,
    /// The `self.x` that a method gives a value, where nothing expects an
    /// error, with the names of the first such method and of its `self`.
    writes: HashMap<&'a str, (&'a str, &'a str)>,
}

impl Class<'_> {
    /// Whether a new instance surely has `attr`, by its `__init__`.
    fn surely_sets(&self, attr: &str) -> bool {
        self.init_sets.contains(attr) && !self.unset.contains(attr)
    }

    fn defines(&self, attr: &str) -> bool {
        self.attrs.contains(attr) || self.assigned.contains(attr)
    }

    /// Whether `attr` is in the `__slots__`; `None` if they are unknown.
    fn has_slot(&self, attr: &str) -> Option<bool> {
        self.slots.as_ref().map(|slots| slots.contains(&attr))
    }

    /// Whether it passes `self` on no more often than `base` does: a new
    /// `helper(self)` may be where an assignment went.
    fn passes_no_more_than(&self, base: &Class) -> bool {
        self.bare_self
            .iter()
            .all(|(to, n)| *n <= count(&base.bare_self, to))
    }
}

/// What a first walk over the whole file finds, for the class walks.
#[derive(Default)]
struct Bindings<'a> {
    /// Ids of the nodes that are bound: assigned, looped over, deleted,
    /// imported, captured.
    targets: HashSet<usize>,
    /// Those of them that get no value: `x: int` and `del x`.
    valueless: HashSet<usize>,
    /// The plain names among them.
    names: HashSet<&'a str>,
}

impl<'a> Facts<'a> {
    fn new(tree: &Tree, src: &'a str) -> Self {
        let mut facts = Facts {
            classes: Vec::new(),
            by_name: HashMap::new(),
            families: Vec::new(),
            stores: HashMap::new(),
            own_stores: HashMap::new(),
            guarded: HashSet::new(),
            dynamic: false,
            monkeypatched: false,
        };
        let mut bound = Bindings::default();
        let mut classes = Vec::new();
        walk(tree, |node| {
            if node.kind() == "class_definition" {
                classes.push(node);
            }
            facts.scan_dynamic(node, src);
            let valueless = match node.kind() {
                "delete_statement" => true,
                "assignment" => node.child_by_field_name("right").is_none(),
                _ => false,
            };
            bindings(node, |leaf| {
                // A `del` list inside a target list is reached twice.
                if !bound.targets.insert(leaf.id()) {
                    return;
                }
                if valueless {
                    bound.valueless.insert(leaf.id());
                }
                if leaf.kind() == "attribute" {
                    let attr = field_text(leaf, "attribute", src);
                    facts.dynamic |= attr == "__class__";
                    *facts.stores.entry(attr).or_insert(0) += 1;
                } else {
                    bound.names.insert(text(leaf, src));
                }
            });
        });
        let mut named: HashMap<&str, usize> = HashMap::new();
        for class in &classes {
            *named.entry(field_text(*class, "name", src)).or_insert(0) += 1;
        }
        for class in classes {
            let mut c = Class::new(class, src, &bound);
            // `class A(A)` extends an `A` from somewhere else.
            let unique = count(&named, c.name) == 1 && !bound.names.contains(c.name);
            c.plain &= unique;
            c.slots = c.slots.filter(|_| unique);
            c.local = c.plain;
            c.plain &= c
                .bases
                .iter()
                .all(|b| *b == "object" || (*b != c.name && named.contains_key(b)));
            facts.classes.push(c);
        }
        facts.link_families();
        facts
    }

    /// Whether the file may set attributes by name, also only for a while.
    fn is_dynamic(&self) -> bool {
        self.dynamic || self.monkeypatched
    }

    /// Note what `node` says about attributes set or tested by name.
    fn scan_dynamic(&mut self, node: Node, src: &'a str) {
        match node.kind() {
            "exec_statement" => self.dynamic = true,
            "identifier" if text(node, src) == "setattr" => {
                let call = node.parent().and_then(|p| p.parent());
                let known = call.is_some_and(|c| {
                    mock_call(c, src).is_some_and(|m| m.function == "monkeypatch.setattr")
                        && c.child_by_field_name("function") == node.parent()
                });
                self.monkeypatched |= known;
                self.dynamic |= !known;
            }
            "identifier" => {
                self.dynamic |= matches!(
                    text(node, src),
                    "__setattr__" | "__dict__" | "vars" | "locals" | "exec" | "eval" | "dir"
                )
            }
            "call" => {
                let function = node.child_by_field_name("function");
                let name = function.map_or("", |f| last_part(f, src));
                if !matches!(name, "hasattr" | "getattr" | "delattr") {
                    return;
                }
                let mut literal = false;
                if let Some(args) = node.child_by_field_name("arguments") {
                    for arg in children(args) {
                        if let Some(s) = plain_string(arg, src) {
                            literal = true;
                            self.guarded.insert(s);
                        }
                    }
                }
                self.dynamic |= name == "hasattr" && !literal;
            }
            _ => {}
        }
    }

    /// Fill `by_name`, `families` and `own_stores` from the classes.
    fn link_families(&mut self) {
        // Union-find: each class points towards its family's root.
        let mut parent: Vec<usize> = (0..self.classes.len()).collect();
        fn root(parent: &mut [usize], mut at: usize) -> usize {
            while parent[at] != at {
                parent[at] = parent[parent[at]];
                at = parent[at];
            }
            at
        }
        for (i, c) in self.classes.iter().enumerate() {
            // Classes that share a name are one family; none is plain.
            let first = *self.by_name.entry(c.name).or_insert(i);
            let (a, b) = (root(&mut parent, i), root(&mut parent, first));
            parent[a] = b;
        }
        for (i, c) in self.classes.iter().enumerate() {
            for base in c.bases.iter().filter_map(|b| self.by_name.get(b)) {
                let (a, b) = (root(&mut parent, i), root(&mut parent, *base));
                parent[a] = b;
            }
        }
        let mut index = HashMap::new();
        for (i, c) in self.classes.iter_mut().enumerate() {
            c.family = *index.entry(root(&mut parent, i)).or_insert_with(|| {
                self.families.push(Family {
                    plain: true,
                    names: HashSet::new(),
                });
                self.families.len() - 1
            });
            let family = &mut self.families[c.family];
            family.plain &= c.plain;
            family.names.extend(&c.names);
            family.names.extend(c.own_stores.keys());
            for (attr, n) in &c.own_stores {
                *self.own_stores.entry(attr).or_insert(0) += n;
            }
        }
    }

    /// The only class called `name`.
    fn class(&self, name: &str) -> Option<usize> {
        self.by_name.get(name).copied()
    }

    fn family(&self, of: usize) -> &Family<'a> {
        &self.families[self.classes[of].family]
    }

    /// Whether nothing in the file may define `attr` on class `of`.
    fn undefined(&self, of: usize, attr: &str) -> bool {
        count(&self.stores, attr) <= count(&self.own_stores, attr)
            && !self.guarded.contains(attr)
            && !self.family(of).names.contains(attr)
    }

    /// Each `self.x` a plain class reads and nothing defines, as (class,
    /// attribute), sorted. `object` supplies many `__x__`, so none counts.
    fn dangling_reads(&self) -> Vec<(&'a str, &'a str)> {
        let mut found = Vec::new();
        for (i, c) in self.classes.iter().enumerate() {
            if c.reads.is_empty() || !self.family(i).plain {
                continue;
            }
            for attr in &c.reads {
                let dunder = attr.starts_with("__") && attr.ends_with("__");
                if !dunder && self.undefined(i, attr) {
                    found.push((c.name, *attr));
                }
            }
        }
        found.sort_unstable();
        found
    }
}

impl<'a> Class<'a> {
    /// The class `node` defines. `plain` leaves out what needs the other
    /// classes of the file.
    fn new(node: Node, src: &'a str, bound: &Bindings<'a>) -> Self {
        let mut c = Class {
            name: field_text(node, "name", src),
            plain: true,
            ..Class::default()
        };
        let mut outer = node.parent();
        c.bare = outer.is_some_and(|p| p.kind() != "decorated_definition");
        let mut dataclass = false;
        if let Some(decorated) = outer.filter(|p| p.kind() == "decorated_definition") {
            outer = decorated.parent();
            for d in decorators(decorated) {
                dataclass |= matches!(text(d, src), "dataclass" | "dataclasses.dataclass");
                c.plain &= matches!(text(d, src), "dataclass" | "dataclasses.dataclass");
            }
        }
        c.plain &= outer.is_some_and(|p| p.kind() == "module");
        if let Some(bases) = node.child_by_field_name("superclasses") {
            c.plain &= children(bases)
                .iter()
                .all(|b| matches!(b.kind(), "identifier" | "comment"));
            visit(bases, |n| {
                if n.kind() == "identifier" {
                    c.bases.insert(text(n, src));
                }
                true
            });
        }
        c.bare &= c.bases.is_empty();
        let Some(body) = node.child_by_field_name("body") else {
            c.plain = false;
            return c;
        };
        let mut methods = Vec::new();
        // `__init__ = f`
        let mut other_init = false;
        visit(body, |n| match n.kind() {
            "function_definition" | "class_definition" => {
                let name = field_text(n, "name", src);
                c.names.insert(name);
                c.attrs.insert(name);
                c.on_class.insert(name);
                if n.kind() == "function_definition" {
                    methods.push(n);
                }
                false
            }
            "assignment" => {
                // `x: int` alone sets nothing, except as a dataclass field.
                let valued = n.child_by_field_name("right").is_some();
                if dataclass || valued {
                    if let Some(left) = n.child_by_field_name("left") {
                        leaves(left, &mut |leaf| {
                            if leaf.kind() == "identifier" {
                                c.attrs.insert(text(leaf, src));
                                if !dataclass {
                                    c.on_class.insert(text(leaf, src));
                                }
                            }
                        });
                    }
                }
                true
            }
            "identifier" => {
                other_init |= text(n, src) == "__init__";
                c.names.insert(text(n, src));
                true
            }
            _ => true,
        });
        c.plain &= !["__slots__", "__getattr__", "__getattribute__"]
            .iter()
            .any(|n| c.names.contains(n));
        visit(body, |n| {
            c.plain &= n.kind() != "identifier" || text(n, src) != "AttributeError";
            c.plain
        });
        if c.names.contains("__slots__") {
            c.slots = literal_slots(node, body, src).filter(|_| {
                !["__new__", "__getattr__", "__getattribute__"]
                    .iter()
                    .any(|n| c.names.contains(n))
            });
        }
        let mut inits = methods
            .iter()
            .filter(|m| field_text(**m, "name", src) == "__init__")
            .peekable();
        c.runs_base_init = node
            .parent()
            .is_some_and(|p| p.kind() != "decorated_definition")
            && !c.names.contains("__new__")
            && inits.peek().is_some() == c.names.contains("__init__")
            && inits.all(|m| starts_with_super(*m, src));
        let is_init = |m: &&Node| field_text(**m, "name", src) == "__init__";
        other_init |= methods.iter().filter(is_init).count() != 1;
        for m in methods {
            c.add_method(m, src, bound);
        }
        if other_init {
            c.init_sets.clear();
        }
        c
    }

    fn add_method(&mut self, method: Node, src: &'a str, bound: &Bindings) {
        let (Some(this), Some(body)) = (
            first_parameter(method, src),
            method.child_by_field_name("body"),
        ) else {
            return;
        };
        // Whether the first parameter is an instance of the class, and
        // whether every read through it can be trusted to run as written.
        let mut instance = !matches!(
            field_text(method, "name", src),
            "__new__" | "__init_subclass__" | "__class_getitem__"
        );
        let mut trusted = instance;
        if let Some(p) = method
            .parent()
            .filter(|p| p.kind() == "decorated_definition")
        {
            for d in decorators(p) {
                let name = last_part(d, src);
                instance &= !matches!(name, "staticmethod" | "classmethod");
                trusted &= TRUSTED.contains(&name);
            }
        }
        let mut rebound = false;
        let mut stores = Vec::new();
        // What each run of an `__init__` directly in the class sets.
        let init = field_text(method, "name", src) == "__init__"
            && method
                .parent()
                .and_then(|p| p.parent())
                .is_some_and(|p| p.kind() == "class_definition");
        let mut returned = false;
        let mut always = Vec::new();
        let mut reads: Vec<(&'a str, usize)> = Vec::new();
        let mut guards: Vec<Range<usize>> = Vec::new();
        // `with raises(..):`, which only the writes mind.
        let mut expected: Vec<Range<usize>> = Vec::new();
        visit(body, |n| {
            match n.kind() {
                "class_definition" => return false,
                "function_definition" | "lambda" => return !has_parameter(n, this, src),
                "return_statement" => returned = true,
                "try_statement" => {
                    if children(n).iter().any(|c| c.kind().starts_with("except")) {
                        guards.push(n.byte_range());
                    }
                }
                // `with suppress(Exception):` is a `try` too.
                "with_statement" => {
                    let caught = children(n)
                        .iter()
                        .any(|c| c.kind() == "with_clause" && mentions(text(*c, src), "suppress"));
                    if caught {
                        guards.push(n.byte_range());
                    }
                    let raises = children(n).iter().any(|c| {
                        c.kind() == "with_clause" && {
                            let clause = text(*c, src).to_lowercase();
                            clause.contains("raises") || clause.contains("suppress")
                        }
                    });
                    if raises {
                        expected.push(n.byte_range());
                    }
                }
                "attribute" => {
                    let object = n.child_by_field_name("object");
                    if object.is_some_and(|o| o.kind() == "identifier" && text(o, src) == this) {
                        let attr = field_text(n, "attribute", src);
                        if bound.targets.contains(&n.id()) {
                            let assigned = !bound.valueless.contains(&n.id());
                            stores.push((attr, assigned, n.start_byte()));
                            if init && !returned && is_set_directly(n, body) {
                                always.push(attr);
                            }
                        } else {
                            self.self_attrs.insert(attr);
                            reads.push((attr, n.start_byte()));
                        }
                    }
                }
                // `case self.x:` compares with the attribute.
                "dotted_name" if n.named_child_count() > 1 => {
                    let parts = children(n);
                    if text(parts[0], src) == this {
                        self.self_attrs.insert(text(parts[1], src));
                    }
                    return false;
                }
                "identifier" if text(n, src) == this => {
                    if bound.targets.contains(&n.id()) {
                        rebound = true;
                    } else if let Some(to) = passed_to(n, src) {
                        *self.bare_self.entry(to).or_insert(0) += 1;
                    }
                }
                _ => {}
            }
            true
        });
        if rebound || !instance {
            return;
        }
        for &(attr, assigned, _) in &stores {
            *self.own_stores.entry(attr).or_insert(0) += 1;
            if assigned {
                self.assigned.insert(attr);
            } else {
                self.unset.insert(attr);
            }
        }
        self.init_sets.extend(always);
        if trusted {
            self.reads.extend(
                reads
                    .into_iter()
                    .filter(|(_, at)| !guards.iter().any(|g| g.contains(at)))
                    .map(|(attr, _)| attr),
            );
            let name = field_text(method, "name", src);
            for (attr, assigned, at) in stores {
                if assigned && !guards.iter().chain(&expected).any(|g| g.contains(&at)) {
                    self.writes.entry(attr).or_insert((name, this));
                }
            }
        }
    }
}

/// The names in the `__slots__` of `class` if they are all that an instance can
/// have: it is at the top level, with no decorator, no base but `object` and no
/// metaclass, and names no `AttributeError`. Its `body` has `__slots__` once,
/// in a statement that gives it a literal tuple or list of plain strings.
fn literal_slots<'a>(class: Node, body: Node, src: &'a str) -> Option<Vec<&'a str>> {
    class.parent().filter(|p| p.kind() == "module")?;
    let explained = class.child_by_field_name("superclasses").map_or(true, |b| {
        children(b).into_iter().all(|b| {
            b.kind() == "comment" || (b.kind() == "identifier" && text(b, src) == "object")
        })
    });
    let mut times = 0;
    let mut expects = false;
    visit(body, |n| {
        if n.kind() == "identifier" {
            times += usize::from(text(n, src) == "__slots__");
            expects |= text(n, src) == "AttributeError";
        }
        true
    });
    if !explained || times != 1 || expects {
        return None;
    }
    let value = children(body)
        .into_iter()
        .filter(|s| s.kind() == "expression_statement")
        .filter_map(|s| s.named_child(0))
        .find(|a| a.kind() == "assignment" && field_text(*a, "left", src) == "__slots__")?
        .child_by_field_name("right")
        .filter(|r| matches!(r.kind(), "tuple" | "list"))?;
    let slots: Vec<&str> = children(value)
        .into_iter()
        .filter(|s| s.kind() != "comment")
        .map(|s| plain_string(s, src))
        .collect::<Option<_>>()?;
    (!slots.contains(&"__dict__")).then_some(slots)
}

/// Whether `target` is given a value by a statement of `body` itself: the
/// `self.x` of `self.x = 1` or `self.x = y = 1`.
fn is_set_directly(target: Node, body: Node) -> bool {
    let mut at = target;
    while let Some(parent) = at.parent() {
        let side = if at == target { "left" } else { "right" };
        match parent.kind() {
            "assignment" if parent.child_by_field_name(side) == Some(at) => {
                if parent.child_by_field_name("right").is_none() {
                    return false;
                }
            }
            "expression_statement" => return at != target && parent.parent() == Some(body),
            _ => return false,
        }
        at = parent;
    }
    false
}

/// Whether the first statement of `init` after its docstring is a call of
/// `super().__init__`.
fn starts_with_super(init: Node, src: &str) -> bool {
    let is_docstring = |n: &Node| {
        n.kind() == "expression_statement" && children(*n)[..].iter().all(|c| c.kind() == "string")
    };
    init.child_by_field_name("body")
        .map(children)
        .unwrap_or_default()
        .into_iter()
        .find(|n| n.kind() != "comment" && !is_docstring(n))
        .is_some_and(|n| text(n, src).starts_with("super().__init__("))
}

/// What the lone identifier `node` is passed to: the called function's text,
/// or the kind of syntax around it. `None` when it is no value of its own:
/// the object or name of an attribute, or a keyword.
fn passed_to<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    let parent = node.parent()?;
    match parent.kind() {
        "attribute" => None,
        "keyword_argument" if parent.child_by_field_name("name") == Some(node) => None,
        "argument_list" | "keyword_argument" => {
            let mut at = parent;
            while at.kind() != "call" {
                at = at.parent()?;
            }
            Some(field_text(at, "function", src))
        }
        kind => Some(kind),
    }
}

/// Call `leaf` on each name or attribute that `node` itself binds.
fn bindings<'t>(node: Node<'t>, mut leaf: impl FnMut(Node<'t>)) {
    match node.kind() {
        "assignment" | "for_statement" | "for_in_clause" => {
            if let Some(left) = node.child_by_field_name("left") {
                leaves(left, &mut leaf);
            }
        }
        "named_expression" => {
            if let Some(name) = node.child_by_field_name("name") {
                leaf(name);
            }
        }
        "aliased_import" | "except_clause" => {
            if let Some(alias) = node.child_by_field_name("alias") {
                leaves(alias, &mut leaf);
            }
        }
        "as_pattern" => match node.child_by_field_name("alias") {
            Some(alias) => leaves(alias, &mut leaf),
            // `case X as name:` has no field for it.
            None => {
                if let Some(name) = children(node).last() {
                    leaves(*name, &mut leaf);
                }
            }
        },
        "delete_statement" | "global_statement" | "nonlocal_statement" | "splat_pattern" => {
            for child in children(node) {
                leaves(child, &mut leaf);
            }
        }
        // An import or a capture (`case x:`), but not the class of a class
        // pattern, nor a dotted value.
        "dotted_name" => {
            let of_class = node.parent().is_some_and(|p| p.kind() == "class_pattern");
            if let ([name], false) = (children(node).as_slice(), of_class) {
                leaf(*name);
            }
        }
        _ => {}
    }
}

/// Call `leaf` on each name and attribute of the target `node`. The object
/// of `self.b.c = 1` or `self.b[0] = 1` is read, not bound.
fn leaves<'t>(node: Node<'t>, leaf: &mut impl FnMut(Node<'t>)) {
    visit(node, |n| match n.kind() {
        "attribute" | "identifier" => {
            leaf(n);
            false
        }
        "pattern_list"
        | "tuple_pattern"
        | "list_pattern"
        | "list_splat_pattern"
        | "list_splat"
        | "tuple"
        | "list"
        | "expression_list"
        | "parenthesized_expression"
        | "as_pattern_target" => true,
        _ => false,
    });
}

/// Visit `node` and what is below it, depth first, skipping the children of
/// each node `enter` returns false for. Iterative, like [`walk`].
fn visit<'t>(node: Node<'t>, mut enter: impl FnMut(Node<'t>) -> bool) {
    let mut cursor = node.walk();
    loop {
        if enter(cursor.node()) && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return;
            }
        }
    }
}

fn children(node: Node) -> Vec<Node> {
    node.named_children(&mut node.walk()).collect()
}

fn text<'a>(node: Node, src: &'a str) -> &'a str {
    src.get(node.byte_range()).unwrap_or("")
}

fn field_text<'a>(node: Node, field: &str, src: &'a str) -> &'a str {
    node.child_by_field_name(field).map_or("", |n| text(n, src))
}

/// The decorators of a `decorated_definition`, without `@` and arguments.
fn decorators(decorated: Node) -> Vec<Node> {
    children(decorated)
        .into_iter()
        .filter(|d| d.kind() == "decorator")
        .filter_map(|d| d.named_child(0))
        .map(|d| match d.kind() {
            "call" => d.child_by_field_name("function").unwrap_or(d),
            _ => d,
        })
        .collect()
}

/// `name` of `a.b.name` or `name`; empty for any other expression.
fn last_part<'a>(node: Node, src: &'a str) -> &'a str {
    match node.kind() {
        "identifier" => text(node, src),
        "attribute" => field_text(node, "attribute", src),
        _ => "",
    }
}

/// The value of a string literal without escapes or interpolation.
fn plain_string<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    if node.kind() != "string" {
        return None;
    }
    match children(node).as_slice() {
        [_, content, _] if content.kind() == "string_content" => {
            Some(text(*content, src)).filter(|s| !s.contains('\\'))
        }
        _ => None,
    }
}

/// The name a parameter binds; `None` for `*args`, `**kw`, `*` and `/`.
fn parameter_name<'a>(p: Node, src: &'a str) -> Option<&'a str> {
    let name = match p.kind() {
        "identifier" => p,
        "typed_parameter" => p.named_child(0)?,
        "default_parameter" | "typed_default_parameter" => p.child_by_field_name("name")?,
        _ => return None,
    };
    (name.kind() == "identifier").then(|| text(name, src))
}

fn first_parameter<'a>(function: Node, src: &'a str) -> Option<&'a str> {
    let parameters = children(function.child_by_field_name("parameters")?);
    let first = parameters.into_iter().find(|p| p.kind() != "comment")?;
    parameter_name(first, src)
}

/// Whether a parameter of `function`, of any kind, is called `name`.
fn has_parameter(function: Node, name: &str, src: &str) -> bool {
    function.child_by_field_name("parameters").is_some_and(|p| {
        children(p).into_iter().any(|p| match p.kind() {
            "list_splat_pattern" | "dictionary_splat_pattern" => {
                p.named_child(0).is_some_and(|n| text(n, src) == name)
            }
            _ => parameter_name(p, src) == Some(name),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::super::{analyze, reparsed};
    use super::*;

    /// The findings, and the most source bytes parsed again at once: 0 if no
    /// tree was asked for, as none is kept.
    fn run_without_trees(files: [(&'static str, [&'static str; 4]); 2]) -> (usize, usize) {
        let files = files.map(|(path, src)| {
            let mut f = analyze(Language::Python, Some(path), src).unwrap();
            f.trees = Default::default();
            f.reparse = true;
            f
        });
        let mut out = Vec::new();
        let peak = reparsed::peak_of(|| run(&files, &[], &mut out));
        (out.len(), peak)
    }

    #[test]
    fn no_tree_is_read_unless_a_removed_attribute_is_newly_read() {
        const K: &str =
            "class K:\n    def __init__(self):\n        self.a = 1\n        self.b = 2\n";
        const WITHOUT: &str = "class K:\n    def __init__(self):\n        self.a = 1\n";
        const EDITED: &str =
            "class K:\n    def __init__(self):\n        self.a = 3\n        self.b = 2\n";
        const OLD: &str = "from k import K\n";
        const READ: &str = "from k import K\n\n\ndef g(k: K):\n    return k.b\n";
        const OTHER: &str = "from k import K\n\n\ndef g(k: K):\n    return k.a\n";
        const NEW: &str = "from k import K\n\n\ndef g():\n    k = K()\n    return k.b\n";
        const NEW_OTHER: &str = "from k import K\n\n\ndef g():\n    k = K()\n    return k.a\n";
        let removed = ("k.py", [K, WITHOUT, K, WITHOUT]);
        let reads = ("main.py", [OLD, OLD, READ, READ]);
        let creates = ("main.py", [OLD, OLD, NEW, NEW]);
        for files in [
            // No attribute was removed.
            [("k.py", [K, EDITED, K, EDITED]), reads],
            [("k.py", [K; 4]), reads],
            [("k.py", [K, EDITED, K, EDITED]), creates],
            [("k.py", [K; 4]), creates],
            // None is newly read.
            [removed, ("main.py", [READ; 4])],
            [removed, ("main.py", [OLD, OLD, OTHER, OTHER])],
            [removed, ("main.py", [NEW; 4])],
            [removed, ("main.py", [OLD, OLD, NEW_OTHER, NEW_OTHER])],
            // One side did both.
            [removed, ("main.py", [OLD, READ, OLD, READ])],
            [removed, ("main.py", [OLD, NEW, OLD, NEW])],
        ] {
            assert_eq!(run_without_trees(files), (0, 0), "{files:?}");
        }
        // One tree at a time, and the count above does see a parse.
        let peak = READ.len().max(K.len());
        assert_eq!(run_without_trees([removed, reads]), (1, peak));
        let peak = NEW.len().max(K.len());
        assert_eq!(run_without_trees([removed, creates]), (1, peak));
    }

    #[test]
    fn no_tree_is_read_unless_a_removed_attribute_is_newly_mocked() {
        const K: &str = "class K:\n    a = 1\n\n    def run(self):\n        return 1\n";
        const RENAMED: &str = "class K:\n    a = 1\n\n    def go(self):\n        return 1\n";
        const EDITED: &str = "class K:\n    a = 1\n\n    def run(self):\n        return 2\n";
        const OLD: &str = "from k import K\n";
        const MOCK: &str = "from unittest.mock import patch\nfrom k import K\n\nwith patch.object(K, \"run\"):\n    pass\n";
        const OTHER: &str = "from unittest.mock import patch\nfrom k import K\n\nwith patch.object(K, \"a\"):\n    pass\n";
        const QUOTED: &str = "from k import K\n\nprint(K, \"run\")\n";
        let removed = ("k.py", [K, RENAMED, K, RENAMED]);
        let mocks = ("main.py", [OLD, OLD, MOCK, MOCK]);
        for files in [
            // No attribute was removed.
            [("k.py", [K, EDITED, K, EDITED]), mocks],
            [("k.py", [K; 4]), mocks],
            // None is newly mocked.
            [removed, ("main.py", [MOCK; 4])],
            [removed, ("main.py", [OLD, OLD, OTHER, OTHER])],
            [removed, ("main.py", [OLD, OLD, QUOTED, QUOTED])],
            // One side did both.
            [removed, ("main.py", [OLD, MOCK, OLD, MOCK])],
        ] {
            assert_eq!(run_without_trees(files), (0, 0), "{files:?}");
        }
        let peak = MOCK.len().max(K.len());
        assert_eq!(run_without_trees([removed, mocks]), (1, peak));
    }

    #[test]
    fn no_tree_is_read_unless_a_removed_slot_is_newly_written() {
        const K: &str = "class K:\n    __slots__ = ('a', 'b')\n";
        const WITHOUT: &str = "class K:\n    __slots__ = ('a',)\n";
        const EDITED: &str = "class K:\n    __slots__ = ('a', 'b', 'c')\n";
        const OLD: &str = "import k as m\n";
        const WRITE: &str = "import k as m\n\n\ndef g():\n    k = m.K()\n    k.b = 2\n";
        const OTHER: &str = "import k as m\n\n\ndef g():\n    k = m.K()\n    k.a = 2\n";
        let removed = ("k.py", [K, WITHOUT, K, WITHOUT]);
        let writes = ("main.py", [OLD, OLD, WRITE, WRITE]);
        for files in [
            // No slot was removed.
            [("k.py", [K, EDITED, K, EDITED]), writes],
            [("k.py", [K; 4]), writes],
            // None is newly written.
            [removed, ("main.py", [WRITE; 4])],
            [removed, ("main.py", [OLD, OLD, OTHER, OTHER])],
            // One side did both.
            [removed, ("main.py", [OLD, WRITE, OLD, WRITE])],
        ] {
            assert_eq!(run_without_trees(files), (0, 0), "{files:?}");
        }
        let peak = WRITE.len().max(K.len());
        assert_eq!(run_without_trees([removed, writes]), (1, peak));
    }

    #[test]
    fn quoted_names_are_whole_strings() {
        let found: Vec<&str> = quoted("a 'b' \"c d\" '' \"e_1\" '2' f").collect();
        assert_eq!(found, ["b", "e_1"]);
        assert_eq!(
            surplus_quoted("'a' 'a' 'b' 'mro' '__c'", "'a' 'b' 'd'"),
            ["a"]
        );
    }

    #[test]
    fn words_are_read_with_the_dot_before_them() {
        let mut found = Vec::new();
        words("a.b .\n c(d. é)..e_1", |w, dotted| found.push((w, dotted)));
        assert_eq!(
            found,
            [
                ("a", false),
                ("b", true),
                ("c", true),
                ("d", false),
                ("é", true),
                ("e_1", true)
            ]
        );
    }
}
