//! Python members that change kind: one side turns the method `K.size` into a
//! property while the other side adds a call `k.size()`, or turns the property
//! into a method while the other side adds a plain read `k.size`. The edits
//! don't touch, so the merge is clean, and the call raises a `TypeError` (the
//! read gets a bound method instead of the value) at runtime. It is reported
//! as a [`FindingKind::ArityMismatch`], the kind for a use that no longer fits
//! how its callee must be called.
//!
//! So is a call on the class itself, `K.make()`, that one side adds while the
//! other drops the `@classmethod` or `@staticmethod` of `make`: nothing passes
//! `self` any more, so the call lacks an argument.
//!
//! And so is an assignment `k.x = 2` that one side adds while the other removes
//! the `@x.setter` of the property `x` and keeps its getter: it raises an
//! `AttributeError`. This one is a [`FindingKind::MissingField`], the kind for
//! a write to something that can no longer be written.
//!
//! # What counts
//!
//! `K` is a top-level class, `size` its only binding of that name (but for the
//! setter of a property that loses it), a `def` without decorators or with one
//! of `@property` and functools' `@cached_property`, `@classmethod` or
//! `@staticmethod`. The kind is known in all four versions, changed on exactly
//! one side, and merged as that side wrote it.
//!
//! A use counts if its receiver surely is a `K`: a name with one binding in
//! its function, which is a parameter annotated `K`, an assignment `k = K(..)`
//! or the first parameter of a method of `K`. Outside functions and classes it
//! is a name whose only binding in the file is a statement `k = K(..)` at the
//! top level.
//!
//! For a method that became a property, a call directly on a new instance
//! counts too: `K(..).size()`, under the name the class is imported as, and
//! `a.K(..).size()`, with the rules for `a.K` below. For both, the class has no
//! base but `object` and no decorator, and its file doesn't mention
//! `__getattr__`, in all four versions. Outside functions, the file must not
//! test what a value is (`callable`, `isinstance`, ...).
//!
//! For a property that became a method, a read directly on a new instance,
//! `K(..).size` or `a.K(..).size`, counts under the same rules, but only where
//! a bound method surely raises: as an operand of an arithmetic or bitwise
//! operator (`K().size + 1`, `-K().size`, `x += K().size`), of a single `<`,
//! `<=`, `>` or `>=`, on the right of a single `in` or `not in`, or indexed,
//! `K().size[0]`. Elsewhere the method may be meant as a value.
//!
//! The value of the property must surely not be callable: its return
//! annotation is made of builtin value types, or it has none and returns only
//! literals, containers, comparisons and arithmetic on them. In a class without
//! a base but `object`, two more values count:
//!
//! - `len(..)`, if nothing binds or stores a `len`;
//! - `self._size`, if the class assigns it only in its `__init__`, each time a
//!   number, string, bool or container literal, and nothing else in the merge
//!   stores an attribute of that name.
//!
//! For a dropped `@classmethod` or `@staticmethod` the receiver must be the
//! class: `K` itself, the name it is imported as, or `a.K` where a top-level
//! `import a` or `import a as m` is the only binding of the module's name in
//! the file, unless something in the merge may replace `K` in its module
//! (`a.K = ..`, `setattr`, `patch`, or a file that can't be read and mentions
//! `K`). The arguments must fit the old signature and leave a required
//! parameter of the merged one unfilled, so `K.run(k)` is fine where the
//! instance is all that `run` needs.
//!
//! For a removed setter the receiver is an instance, as for a method that
//! became a property. The getter is a plain `@property` and the class has no
//! base but `object` and no decorator, not even `@dataclass`, and its file
//! doesn't mention `__setattr__`, in all four versions. A use is anything that
//! stores the attribute: `k.x = 2`, `k.x += 1`, or `k.x` as a target of a `for`,
//! a `with` or an unpacking, but not `del k.x`, `k.x: int` or `k.x[0] = 1`.
//!
//! It must also be new. Misuses of `.size` on any receiver are counted in all
//! four versions, because a type hint, a removed guard or another import can
//! make the receiver of an old use readable without adding one. The merge must
//! have more of them than the side that changed the kind, and the other side
//! more than base, by more than the new ones with an unsure receiver explain:
//! per file, and over all files, so that moved code stays quiet.
//!
//! The rest is unknown, and reports nothing:
//!
//! - a property that may return something callable. Without an annotation that
//!   includes `return self._size` if `__init__` assigns it `None`, a name, a
//!   call or a parameter; if anything else stores a `_size`, even an unrelated
//!   class; if the class body or its `__slots__` names it; or if it is called
//!   `__size`. It also includes `self._size` and `len(..)` in a class with a
//!   base;
//! - a module-level `k` that is bound twice, bound inside a block such as an
//!   `if`, or used inside a function, or in a file that tests what it got
//!   (`callable`, `isinstance`, ...);
//! - an abstract member or one that only raises: a subclass outside the merge
//!   may still define the old kind;
//! - a class with a metaclass or an unknown decorator, a `Protocol`, and a
//!   file that mentions `setattr`, `__getattribute__` or `__new__`;
//! - a member that a subclass may override, or that any file assigns to;
//! - for a removed setter, where the use is such an assignment itself: any
//!   other store of an `.x` on an unsure receiver, even of an unrelated class,
//!   or a guarded one; a `del` of an `.x`; a file that mentions `K` or `x`
//!   beside `setattr`, `__setattr__`, `patch` or `__dict__`; and a setter that
//!   raises as a statement of its own body, since the use never worked;
//! - a use in a file with a star import, or that mentions `setattr` or
//!   `patch`;
//! - a use in a `try` with an `except`, in a `with` for an expected error, in a
//!   lambda (`assertRaises(TypeError, lambda: k.size())`), in a test that is
//!   expected to fail (`xfail`, `expectedFailure`), or in a function that tests
//!   what it got (`callable`, `isinstance`, ...).
//!
//! Also missed, for a use directly on a new instance:
//!
//! - a read `K().size` after a property became a method that is passed on,
//!   stored, returned or tested, compared with `==` or `is` or in a chain
//!   (`0 < K().size < 3`), on the right of a `%`, which may format a string, or
//!   a key or a bound of a slice, `xs[K().size]`;
//! - `k = a.K(); k.size()`, and a receiver in parentheses, `(K()).size()`;
//! - a class reached through a package, `import p.a; p.a.K().size()`;
//! - a class with a decorator, also `@dataclass`, or a base but `object`.
//!
//! Also missed, for a dropped `@classmethod` or `@staticmethod`:
//!
//! - a class with any base but `object`, which may bring a metaclass, and a
//!   member whose name starts with `__`;
//! - a class reached another way: `cls.make()`, `type(k).make()` and
//!   `k = K; k.make()`, or imported inside a function or an `if`;
//! - a class reached through a package, `import p.a; p.a.K.make()`, or through
//!   a module that `from p import a` imports;
//! - `a.K.make()` in a file that names `a` in a second import, such as
//!   `from a import X` beside `import a`;
//! - a call with `*args` or `**kwargs`;
//! - a call that breaks the new signature in another way too, such as one
//!   without a required keyword-only parameter;
//! - a call `k.make()` on an instance that the other side rewrote to
//!   `K.make()`: it counts as an old use;
//! - the reverse, a method that became a class or static method.
//!
//! Also missed, for a removed setter:
//!
//! - a class with any base but `object`, which may define `__setattr__`, and a
//!   property whose name starts with `__`;
//! - a property that also has a deleter, or is built with `property(get, set)`;
//! - `k = a.K(); k.x = 2`, as above.
//!
//! # Cost
//!
//! The entities say whether a side changed the decorators of a method to or
//! from a property, dropped a `@classmethod` or `@staticmethod`, or removed the
//! setter of a property. Without that no tree is read, let alone parsed again,
//! nor when no file that the other side changed mentions the member once merged.

use super::arity::{py_module_paths, py_param_list, ParamRole};
use super::{
    mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS,
};
use crate::{EntityKind, Language};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// How a member of a class is defined.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Without a decorator that matters.
    Method,
    Property,
    Class,
    Static,
}

/// What one version of a file says about a member of a class.
struct Member<'a> {
    kind: Kind,
    /// Its parameters, `self` or `cls` too; `None` when one is unclear.
    params: Option<Params<'a>>,
    /// For a property whose value surely can't be called, the names that this
    /// rests on: `len`, or attributes that nothing else may store.
    plain: Option<Vec<&'a str>>,
    /// `K(..)` surely makes a `K`: it has no base that may decide otherwise.
    constructs: bool,
    /// `K(..).size` surely is this member: the class has no base but `object`
    /// and no decorator, and its file doesn't mention `__getattr__`.
    bare: bool,
    /// A property with a `@size.setter`.
    setter: bool,
    /// An assignment to `K(..).size` surely fails if there is no setter, and
    /// nothing says that it already did with the one there is.
    locked: bool,
    /// Where the class is.
    class: Range<usize>,
}

/// The parameters of a function.
#[derive(Default)]
struct Params<'a> {
    /// Those that a positional argument can fill, in order.
    slots: Vec<Slot<'a>>,
    /// Those after `*`, with whether a call must pass them.
    keyword_only: Vec<(&'a str, bool)>,
    /// It has `*args`.
    variadic: bool,
    /// It has `**kwargs`.
    any_keyword: bool,
}

struct Slot<'a> {
    name: &'a str,
    required: bool,
    /// Before a `/`: no keyword can fill it.
    positional_only: bool,
}

/// How the arguments of a call fit some [`Params`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fit<'a> {
    Fits,
    /// All of them have a place, but this required parameter gets none.
    Lacks(&'a str),
    No,
}

/// What a member became.
enum Became<'a> {
    Property,
    /// A method that was a property.
    Method,
    /// An instance method that was a class or static method.
    Instance {
        /// The signature the author of a new call saw.
        old: Params<'a>,
        /// How many arguments the old kind passed by itself: `cls`, or none.
        implicit: usize,
        new: Params<'a>,
    },
    /// A property without the setter that it had.
    ReadOnly,
}

/// The member that changed its kind.
struct Changed<'f, 'a> {
    home: &'f FileAnalysis<'a>,
    class: &'a str,
    name: &'a str,
    became: Became<'a>,
    /// [`Member::constructs`], per version.
    constructs: [bool; 4],
    /// A use on a new instance `K(..)` itself counts: the member became a
    /// property or was one, and is [`Member::bare`] in every version.
    direct: bool,
    /// `mod.K` surely is the class: nothing in the merge may replace `K` in
    /// its module. Only worked out for what became an instance method and for
    /// [`direct`](Self::direct) uses, the ones that look at `mod.K`.
    through_module: bool,
}

/// A misuse of the member's name on some receiver.
struct Use<'a> {
    /// The functions and classes around it, outermost last.
    place: String,
    receiver: &'a str,
    /// The receiver surely is an instance of the class (or the class, for a
    /// class or static method), and nothing around the use expects it to fail.
    sure: bool,
    /// It reads the attribute of a new instance, `K(..).size`, though the
    /// member became a method.
    direct: bool,
    /// A [`direct`](Self::direct) read that a method there doesn't break: it
    /// is passed on as a value, or the read is guarded. Unlike for other uses,
    /// one with the same place and receiver may be sure, so the two are counted
    /// apart. It doesn't depend on whether the file can name the class: an old
    /// read must stay the same one when the other side adds the import.
    harmless: bool,
    /// The whole expression: the call, the attribute that is read, or for a
    /// [`direct`](Self::direct) read the [`operation`] on it.
    text: &'a str,
    /// The line it starts on, from 1.
    line: usize,
    /// The parameter that a call on the class leaves without an argument.
    lacks: &'a str,
}

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    for home in files.iter().filter(|f| readable(f)) {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            for (class, name) in candidates(home, side.version()) {
                check_member(files, opaque, home, side, class, name, out);
            }
        }
    }
}

/// The (class, member) pairs of `home` whose decorators version `x` changed
/// to or from something like a property, or from something like a class or
/// static method, or whose setter it removed. Reads no tree.
fn candidates<'a>(home: &FileAnalysis<'a>, x: usize) -> Vec<(&'a str, &'a str)> {
    if home.src[x] == home.src[BASE] {
        return Vec::new();
    }
    let base = member_kinds(home, BASE);
    if base.is_empty() {
        return Vec::new();
    }
    let new = member_kinds(home, x);
    base.into_iter()
        .filter(|(member, old)| {
            new.get(member).is_some_and(|n| {
                n.property != old.property || old.on_class && !n.on_class || old.setter && !n.setter
            })
        })
        .filter_map(|(member, _)| {
            // The names as slices of the source, which outlives the entities.
            let src = home.src[BASE];
            let find = |word: &str| src.find(word).and_then(|i| src.get(i..i + word.len()));
            let (class, name) = member.split_once('.')?;
            find(class).zip(find(name))
        })
        .collect()
}

/// What the decorators of a method look like.
struct Looks {
    property: bool,
    /// `@classmethod` or `@staticmethod`.
    on_class: bool,
    /// A later definition of the name is its `@size.setter`.
    setter: bool,
}

/// Each `Class.member` method of version `v`, and what it looks like.
fn member_kinds<'f>(home: &'f FileAnalysis, v: usize) -> BTreeMap<&'f str, Looks> {
    let src = home.src[v];
    let mut out: BTreeMap<&str, Looks> = BTreeMap::new();
    for e in home.entities[v].iter() {
        if e.kind != EntityKind::Method {
            continue;
        }
        let Some((_, name)) = e.name.split_once('.') else {
            continue;
        };
        if name.contains('.') || e.name.contains('/') {
            continue;
        }
        let Some(span) = src.get(e.span.clone()) else {
            continue;
        };
        let mut head = span
            .lines()
            .map(str::trim)
            .take_while(|l| !l.starts_with("def ") && !l.starts_with("async "))
            .filter(|l| l.starts_with('@'));
        // `K.size#2` is the second definition of `K.size`.
        if let Some((first, _)) = e.name.split_once('#') {
            if let Some(looks) = out.get_mut(first) {
                looks.setter |= head.any(|l| l.contains(".setter"));
            }
            continue;
        }
        let mut looks = Looks {
            property: false,
            on_class: false,
            setter: false,
        };
        for l in head {
            looks.property |= l.contains("property");
            looks.on_class |= l.contains("classmethod") || l.contains("staticmethod");
        }
        out.insert(e.name.as_str(), looks);
    }
    out
}

/// Report the uses of `class.name` of `home` that broke because `side`
/// changed its kind.
fn check_member<'a>(
    files: &[FileAnalysis<'a>],
    opaque: &[&str],
    home: &FileAnalysis<'a>,
    side: MergeSide,
    class: &'a str,
    name: &'a str,
    out: &mut Vec<Finding>,
) {
    let (x, y) = (side.version(), side.other().version());
    // The other side can only have added a use to a file it changed.
    let may_add =
        |f: &FileAnalysis| f.src[y] != f.src[BASE] && mentions(f.src[MERGED], name) && readable(f);
    if !files.iter().any(may_add) {
        return;
    }
    let read = |v: usize| member(&*home.tree(v)?, home.src[v], class, name);
    let (Some(new), Some(base)) = (read(x), read(BASE)) else {
        return;
    };
    let read_only =
        (base.kind, new.kind) == (Kind::Property, Kind::Property) && base.setter && !new.setter;
    let instance = match (base.kind, new.kind) {
        _ if read_only => false,
        _ if base.setter || new.setter => return,
        (Kind::Method, Kind::Property) | (Kind::Property, Kind::Method) => false,
        (Kind::Class | Kind::Static, Kind::Method) => true,
        _ => return,
    };
    let (Some(other), Some(merged)) = (read(y), read(MERGED)) else {
        return;
    };
    if (other.kind, other.setter) != (base.kind, base.setter)
        || (merged.kind, merged.setter) != (new.kind, new.setter)
    {
        return;
    }
    let mut constructs = [false; 4];
    for (v, m) in [(BASE, &base), (x, &new), (y, &other), (MERGED, &merged)] {
        constructs[v] = m.constructs;
    }
    let direct = !instance && [&base, &new, &other, &merged].iter().all(|m| m.bare);
    let mut trusted = Vec::new();
    let became = if read_only {
        // `__x` has another name outside the class.
        if name.starts_with("__") || ![&base, &new, &other, &merged].iter().all(|m| m.locked) {
            return;
        }
        Became::ReadOnly
    } else if instance {
        // `__init_subclass__` is a class method without the decorator, and
        // `__x` has another name outside the class. A base may bring a
        // metaclass, which decides what `K.make` is.
        if name.starts_with("__") || constructs.contains(&false) {
            return;
        }
        let (Some(old), Some(new)) = (other.params, merged.params) else {
            return;
        };
        Became::Instance {
            old,
            implicit: usize::from(base.kind == Kind::Class),
            new,
        }
    } else if new.kind == Kind::Property {
        let (Some(new), Some(merged)) = (new.plain, merged.plain) else {
            return;
        };
        trusted.extend(new.into_iter().chain(merged));
        Became::Property
    } else {
        let (Some(base), Some(other)) = (base.plain, other.plain) else {
            return;
        };
        trusted.extend(base.into_iter().chain(other));
        Became::Method
    };
    trusted.sort_unstable();
    trusted.dedup();
    let attribute = format!(".{class}");
    let through_module = (instance || direct)
        && files
            .iter()
            .any(|f| readable(f) && f.src[MERGED].contains(&attribute))
        && !opaque.iter().any(|t| mentions(t, class))
        && !files.iter().any(|f| may_store(f, class));
    let changed = Changed {
        home,
        class,
        name,
        became,
        constructs,
        direct,
        through_module,
    };

    // The merged uses first: mostly there are none.
    let files_uses = |v: usize| -> Option<Vec<Vec<Use<'a>>>> {
        let python = files.iter().filter(|f| readable(f));
        python.map(|f| uses(files, f, v, &changed)).collect()
    };
    let Some(after) = files_uses(MERGED) else {
        return;
    };
    if !after.iter().flatten().any(|u| u.sure) {
        return;
    }
    // Each use is a store of the name: an unsure one may be `K.x = ..`, which
    // replaces the property.
    if read_only && after.iter().flatten().any(|u| !u.sure) {
        return;
    }
    let (Some(in_x), Some(in_y), Some(in_base)) = (files_uses(x), files_uses(y), files_uses(BASE))
    else {
        return;
    };
    let total = added(in_x.iter().flatten(), after.iter().flatten());
    if total == 0 || added(in_base.iter().flatten(), in_y.iter().flatten()) == 0 {
        return;
    }
    let mut broken = Vec::new();
    let sides = after.iter().zip(&in_x).zip(in_y.iter().zip(&in_base));
    for (f, ((m, x), (y, b))) in files.iter().filter(|f| readable(f)).zip(sides) {
        let new = added(x, m).min(total);
        if new == 0 || added(b, y) == 0 {
            continue;
        }
        // Name one that is new here, and not moved here from another file.
        let fresh = |u: &&Use| {
            u.sure
                && count(m, u) > count(x, u)
                && count(after.iter().flatten(), u) > count(in_x.iter().flatten(), u)
        };
        let mut named = m.iter().find(fresh);
        if instance || named.is_some_and(|u| u.direct) {
            // The message has a line, which should not be that of an old use.
            let unseen = |u: &&Use| !x.iter().any(|o| o.place == u.place && o.text == u.text);
            named = m.iter().filter(fresh).find(unseen).or(named);
        }
        if let Some(named) = named {
            broken.push((f, named, new));
        }
    }
    if broken.is_empty()
        || opaque
            .iter()
            .any(|t| mentions(t, class) && mentions(t, name))
        || files.iter().any(|f| match changed.became {
            Became::ReadOnly => may_replace(f, class, name),
            _ => may_store(f, name),
        })
        || overridden(files, home, &merged.class, class, name)
        || trusted.iter().any(|trusted| {
            opaque.iter().any(|t| mentions(t, trusted))
                || files
                    .iter()
                    // `literal_attribute` has checked the stores in `home`.
                    .any(|f| !std::ptr::eq(f, home) && may_store_unseen(f, trusted))
                || overridden(files, home, &merged.class, class, trusted)
        })
    {
        return;
    }
    for (f, named, new) in broken {
        let receiver = named.receiver;
        let (kind, did, what) = match changed.became {
            Became::Property => (
                FindingKind::ArityMismatch,
                format!("made `{class}.{name}` a property"),
                format!("`{}.{name}()`", without_arguments(receiver)),
            ),
            Became::Method if named.direct => (
                FindingKind::ArityMismatch,
                format!("made `{class}.{name}` a method"),
                format!(
                    "a read of `{}.{name}` (line {}) without calling it",
                    without_arguments(receiver),
                    named.line
                ),
            ),
            Became::Method => (
                FindingKind::ArityMismatch,
                format!("made `{class}.{name}` a method"),
                format!("a read of `{receiver}.{name}` without calling it"),
            ),
            Became::Instance { .. } => (
                FindingKind::ArityMismatch,
                format!("made `{class}.{name}` an instance method"),
                format!(
                    "`{receiver}.{name}(..)` on the class (line {}), which lacks the argument `{}`",
                    named.line, named.lacks
                ),
            ),
            Became::ReadOnly => (
                FindingKind::MissingField,
                format!("removed the setter of `{class}.{name}`"),
                format!("an assignment to `{}.{name}`", without_arguments(receiver)),
            ),
        };
        let times = match new {
            1 => String::new(),
            n => format!(" ({n} such uses)"),
        };
        out.push(Finding {
            path: f.path.map(str::to_string),
            kind,
            symbol: name.to_string(),
            side: Some(side),
            message: format!(
                "{} {did}, but {} added {what}{times}",
                side.name(),
                side.other().name(),
            ),
        });
    }
}

/// The receiver of a use for a message: `K(..)` for a call with arguments,
/// which may be long or take several lines.
fn without_arguments(receiver: &str) -> Cow<'_, str> {
    match receiver.split_once('(') {
        Some((class, arguments)) if arguments != ")" => {
            Cow::Owned(format!("{}(..)", class.trim_end()))
        }
        _ => Cow::Borrowed(receiver),
    }
}

/// How many of `uses` are in the same place, on the same receiver, as `like`,
/// and as [`harmless`](Use::harmless).
fn count<'u, 'a: 'u>(uses: impl IntoIterator<Item = &'u Use<'a>>, like: &Use) -> usize {
    uses.into_iter()
        .filter(|u| {
            u.receiver == like.receiver && u.place == like.place && u.harmless == like.harmless
        })
        .count()
}

/// How many sure uses `after` surely has that `before` doesn't: by how many
/// uses it grew, whatever their receivers, less those that may be new ones
/// with an unsure receiver.
///
/// An unsure use is an old one if `before` has one left with its place and
/// receiver, at best one that is as [`harmless`](Use::harmless). The sure reads
/// on a new instance take theirs first, so that a value read added beside an
/// old `K().size + 1` isn't taken for that one.
fn added<'u, 'a: 'u>(
    before: impl IntoIterator<Item = &'u Use<'a>>,
    after: impl IntoIterator<Item = &'u Use<'a>>,
) -> usize {
    fn take(n: &mut usize) -> bool {
        let any = *n > 0;
        *n = n.saturating_sub(1);
        any
    }
    let mut old = 0usize;
    // How many are left that break, and that are harmless.
    let mut left: HashMap<_, (usize, usize)> = HashMap::new();
    for u in before {
        old += 1;
        let (breaking, harmless) = left.entry((u.place.as_str(), u.receiver)).or_default();
        *(if u.harmless { harmless } else { breaking }) += 1;
    }
    let mut new = 0usize;
    let mut unsure = Vec::new();
    for u in after {
        new += 1;
        if !u.sure {
            unsure.push(u);
        } else if u.direct {
            if let Some((breaking, _)) = left.get_mut(&(u.place.as_str(), u.receiver)) {
                take(breaking);
            }
        }
    }
    // First those that are still as harmless, then those that no longer are.
    for same in [true, false] {
        unsure.retain(|u| {
            let Some((breaking, harmless)) = left.get_mut(&(u.place.as_str(), u.receiver)) else {
                return true;
            };
            !take(if u.harmless == same {
                harmless
            } else {
                breaking
            })
        });
    }
    let unsure = unsure.len();
    new.saturating_sub(old + unsure)
}

/// Whether `f` is a Python file whose four versions all parse.
fn readable(f: &FileAnalysis) -> bool {
    f.lang == Language::Python && [BASE, OURS, THEIRS, MERGED].iter().all(|&v| f.tree_ok(v))
}

fn text<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    src.get(node.byte_range())
}

/// The named children of `node` without comments.
fn children<'t>(node: Node<'t>) -> Vec<Node<'t>> {
    node.named_children(&mut node.walk())
        .filter(|c| c.kind() != "comment")
        .collect()
}

/// The nodes around `node`, inside out.
fn ancestors(node: Node) -> impl Iterator<Item = Node> {
    std::iter::successors(node.parent(), |n| n.parent())
}

/// The statement `outer`, or the definition a `decorated_definition` wraps.
fn undecorated(outer: Node) -> Node {
    match outer.kind() {
        "decorated_definition" => outer.child_by_field_name("definition").unwrap_or(outer),
        _ => outer,
    }
}

fn def_name<'a>(def: Node, src: &'a str) -> Option<&'a str> {
    text(def.child_by_field_name("name")?, src)
}

/// The expressions of the decorators of `outer`, without the `@`.
fn decorators<'a>(outer: Node, src: &'a str) -> Vec<&'a str> {
    if outer.kind() != "decorated_definition" {
        return Vec::new();
    }
    children(outer)
        .into_iter()
        .filter(|d| d.kind() == "decorator")
        .map(|d| d.named_child(0).and_then(|e| text(e, src)).unwrap_or(""))
        .collect()
}

/// The only top-level class called `class`, as (statement, definition), if
/// nothing else in the file binds its name.
fn find_class<'t>(root: Node<'t>, src: &str, class: &str) -> Option<(Node<'t>, Node<'t>)> {
    let (outer, def) = children(root)
        .into_iter()
        .map(|outer| (outer, undecorated(outer)))
        .find(|(_, def)| def.kind() == "class_definition" && def_name(*def, src) == Some(class))?;
    (bindings(root, class, src) == 1).then_some((outer, def))
}

/// The member `name` of `class` in the version with this `tree` and `src`;
/// `None` when its kind is unsure.
fn member<'a>(tree: &Tree, src: &'a str, class: &str, name: &str) -> Option<Member<'a>> {
    if ["setattr", "__getattribute__", "__new__"]
        .iter()
        .any(|word| mentions(src, word))
    {
        return None;
    }
    let root = tree.root_node();
    let (outer, def) = find_class(root, src, class)?;
    if any_under(root, |n| n.kind() == "wildcard_import") {
        return None;
    }
    let harmless = decorators(outer, src).iter().all(|d| {
        let d = d.split('(').next().unwrap_or(d).trim();
        matches!(d, "dataclass" | "dataclasses.dataclass")
    });
    let bases = def
        .child_by_field_name("superclasses")
        .map(children)
        .unwrap_or_default();
    let unsure_base = |b: &Node| {
        matches!(
            b.kind(),
            "keyword_argument" | "list_splat" | "dictionary_splat"
        ) || text(*b, src).map_or(true, |t| mentions(t, "Protocol"))
    };
    if !harmless || bases.iter().any(unsure_base) {
        return None;
    }

    let mut found = None;
    let mut setter = None;
    for stmt in children(def.child_by_field_name("body")?) {
        let inner = undecorated(stmt);
        if inner.kind() != "function_definition" {
            if !is_string(stmt) && mentions(text(stmt, src)?, name) {
                return None; // It may bind the name too.
            }
        } else if def_name(inner, src)? == name {
            if found.is_none() {
                found = Some((stmt, inner));
            } else if setter.is_some() || !is_setter(stmt, src, name) {
                return None; // A `@size.deleter`, or an overload.
            } else {
                setter = Some(inner);
            }
        } else if decorators(stmt, src).iter().any(|d| mentions(d, name)) {
            return None;
        }
    }
    let (stmt, function) = found?;
    if is_stub(function) {
        return None;
    }
    let mut kind = Kind::Method;
    for d in decorators(stmt, src) {
        let builtin = || bindings(root, d, src) == 0;
        let (is, known) = match d {
            "override" | "typing.override" => continue,
            "classmethod" => (Kind::Class, builtin()),
            "staticmethod" => (Kind::Static, builtin()),
            "property" => (Kind::Property, builtin()),
            "cached_property" => (
                Kind::Property,
                imports_from_functools(root, src) && bindings(root, "cached_property", src) == 1,
            ),
            "functools.cached_property" => (
                Kind::Property,
                imports_functools(root, src) && bindings(root, "functools", src) == 1,
            ),
            _ => return None,
        };
        if !known || kind != Kind::Method {
            return None;
        }
        kind = is;
    }
    let constructs = bases.iter().all(|b| text(*b, src) == Some("object"));
    // `@cached_property` lets an instance store its own value.
    let locked = constructs
        && decorators(outer, src).is_empty()
        && !mentions(src, "__setattr__")
        && decorators(stmt, src).contains(&"property")
        && !setter.is_some_and(raises);
    let plain = || {
        let body = PropertyBody {
            root,
            class: def,
            function,
            constructs,
            src,
        };
        body.returns_plain()
    };
    Some(Member {
        kind,
        params: function
            .child_by_field_name("parameters")
            .and_then(|p| read_params(p, src)),
        plain: (kind == Kind::Property).then(plain).flatten(),
        constructs,
        bare: constructs && decorators(outer, src).is_empty() && !mentions(src, "__getattr__"),
        setter: setter.is_some(),
        locked,
        class: def.byte_range(),
    })
}

/// Whether the only decorator of the method `stmt` is `@name.setter`.
fn is_setter(stmt: Node, src: &str, name: &str) -> bool {
    matches!(decorators(stmt, src).as_slice(), [only] if only.strip_suffix(".setter") == Some(name))
}

/// Whether a statement directly in the body of `function` raises.
fn raises(function: Node) -> bool {
    function.child_by_field_name("body").map_or(true, |body| {
        children(body).iter().any(|s| s.kind() == "raise_statement")
    })
}

/// The parameters of the `parameters` node; `None` when one is unclear.
fn read_params<'a>(parameters: Node, src: &'a str) -> Option<Params<'a>> {
    let mut out = Params::default();
    for p in py_param_list(parameters) {
        let required = match p.role {
            ParamRole::Variadic => {
                out.variadic = true;
                continue;
            }
            ParamRole::KeywordSplat => {
                out.any_keyword = true;
                continue;
            }
            ParamRole::Separator => {
                if p.node.kind() == "positional_separator" {
                    out.slots.iter_mut().for_each(|s| s.positional_only = true);
                }
                continue;
            }
            ParamRole::Required => true,
            ParamRole::Optional => false,
            ParamRole::KeywordOnly => p.node.child_by_field_name("value").is_none(),
            ParamRole::NotArgument | ParamRole::Unknown => return None,
        };
        let name = match p.node.kind() {
            "identifier" => p.node,
            "typed_parameter" => *children(p.node).first()?,
            _ => p.node.child_by_field_name("name")?,
        };
        if name.kind() != "identifier" {
            return None;
        }
        let name = text(name, src)?;
        if p.role == ParamRole::KeywordOnly {
            out.keyword_only.push((name, required));
        } else {
            out.slots.push(Slot {
                name,
                required,
                positional_only: false,
            });
        }
    }
    Some(out)
}

/// How the arguments of `call`, after `implicit` positional ones that Python
/// passes by itself, fit `params`; `None` when `*` or `**` hides some.
fn fit<'a>(params: &Params<'a>, call: Node, implicit: usize, src: &str) -> Option<Fit<'a>> {
    let arguments = call.child_by_field_name("arguments")?;
    let mut filled = implicit;
    let mut keywords = Vec::new();
    if arguments.kind() == "argument_list" {
        for a in children(arguments) {
            match a.kind() {
                "list_splat" | "dictionary_splat" => return None,
                "keyword_argument" => keywords.push(text(a.child_by_field_name("name")?, src)?),
                _ => filled += 1,
            }
        }
    } else {
        filled += 1; // `f(x for x in xs)`
    }
    if filled > params.slots.len() && !params.variadic {
        return Some(Fit::No);
    }
    for k in &keywords {
        let slot = params
            .slots
            .iter()
            .position(|s| s.name == *k && !s.positional_only);
        let fits = match slot {
            Some(i) => i >= filled,
            None => params.any_keyword || params.keyword_only.iter().any(|(name, _)| name == k),
        };
        if !fits {
            return Some(Fit::No);
        }
    }
    let lacks_keyword = |&(name, required): &(&str, bool)| required && !keywords.contains(&name);
    if params.keyword_only.iter().any(lacks_keyword) {
        return Some(Fit::No);
    }
    let lacks = params
        .slots
        .iter()
        .skip(filled)
        .find(|s| s.required && (s.positional_only || !keywords.contains(&s.name)));
    Some(lacks.map_or(Fit::Fits, |s| Fit::Lacks(s.name)))
}

/// Whether `stmt` is only a string, as a docstring is.
fn is_string(stmt: Node) -> bool {
    stmt.kind() == "expression_statement" && children(stmt).iter().all(|e| e.kind() == "string")
}

/// Whether `function` does nothing but raise, so that a subclass must
/// define the real one.
fn is_stub(function: Node) -> bool {
    function.child_by_field_name("body").map_or(true, |body| {
        children(body).into_iter().all(|s| {
            matches!(s.kind(), "raise_statement" | "pass_statement")
                || is_string(s)
                || s.kind() == "expression_statement"
                    && children(s).iter().all(|e| e.kind() == "ellipsis")
        })
    })
}

/// Whether a top-level `from functools import cached_property` binds that
/// name.
fn imports_from_functools(root: Node, src: &str) -> bool {
    children(root).into_iter().any(|s| {
        s.kind() == "import_from_statement"
            && s.child_by_field_name("module_name")
                .and_then(|m| text(m, src))
                == Some("functools")
            && s.children_by_field_name("name", &mut s.walk())
                .any(|n| text(n, src) == Some("cached_property"))
    })
}

/// Whether a top-level `import functools` binds that name.
fn imports_functools(root: Node, src: &str) -> bool {
    children(root).into_iter().any(|s| {
        s.kind() == "import_statement"
            && s.children_by_field_name("name", &mut s.walk())
                .any(|n| text(n, src) == Some("functools"))
    })
}

/// The function of a property, and what its value may depend on.
struct PropertyBody<'t, 'a> {
    root: Node<'t>,
    /// The definition of its class.
    class: Node<'t>,
    function: Node<'t>,
    /// [`Member::constructs`].
    constructs: bool,
    src: &'a str,
}

impl<'a> PropertyBody<'_, 'a> {
    /// The names that [`Member::plain`] rests on if what the function returns
    /// surely can't be called.
    fn returns_plain(&self) -> Option<Vec<&'a str>> {
        let function = self.function;
        // `async def`: the property gives a coroutine.
        if function.child(0).is_some_and(|c| c.kind() == "async") {
            return None;
        }
        let mut names = Vec::new();
        if let Some(annotation) = function.child_by_field_name("return_type") {
            return plain_type(self.root, annotation, self.src).then_some(names);
        }
        let mut returns = 0;
        let mut todo = vec![function.child_by_field_name("body")?];
        while let Some(n) = todo.pop() {
            match n.kind() {
                "function_definition" | "class_definition" | "lambda" => {}
                "return_statement" => {
                    returns += 1;
                    if !children(n)
                        .into_iter()
                        .all(|value| self.plain_value(value, &mut names))
                    {
                        return None;
                    }
                }
                _ => todo.extend(children(n)),
            }
        }
        (returns > 0).then_some(names)
    }

    /// Whether the expression `node` surely gives a value that can't be
    /// called. Adds the names that this rests on to `names`.
    fn plain_value(&self, node: Node, names: &mut Vec<&'a str>) -> bool {
        let mut todo = vec![node];
        while let Some(n) = todo.pop() {
            match n.kind() {
                "integer"
                | "float"
                | "string"
                | "concatenated_string"
                | "true"
                | "false"
                | "none"
                | "list"
                | "dictionary"
                | "set"
                | "tuple"
                | "expression_list"
                | "list_comprehension"
                | "dictionary_comprehension"
                | "set_comprehension"
                | "generator_expression"
                | "comparison_operator"
                | "not_operator" => {}
                "parenthesized_expression"
                | "binary_operator"
                | "unary_operator"
                | "boolean_operator" => todo.extend(children(n)),
                "conditional_expression" => match children(n).as_slice() {
                    [then, _, other] => todo.extend([*then, *other]),
                    _ => return false,
                },
                "call" if self.constructs && self.is_len(n) => names.push("len"),
                "attribute" if self.constructs => match self.literal_attribute(n) {
                    Some(name) => names.push(name),
                    None => return false,
                },
                _ => return false,
            }
        }
        true
    }

    /// Whether `call` is a call of the builtin `len`, which gives an `int`.
    fn is_len(&self, call: Node) -> bool {
        let one_argument = call
            .child_by_field_name("arguments")
            .filter(|a| a.kind() == "argument_list")
            .is_some_and(|a| {
                matches!(children(a).as_slice(), [only] if !matches!(
                    only.kind(),
                    "list_splat" | "dictionary_splat" | "keyword_argument"
                ))
            });
        one_argument
            && call
                .child_by_field_name("function")
                .is_some_and(|f| f.kind() == "identifier" && text(f, self.src) == Some("len"))
            && !["builtins", "globals", "exec"]
                .iter()
                .any(|word| mentions(self.src, word))
            && bindings(self.root, "len", self.src) == 0
    }

    /// The name of the `attribute` node if it is one of `self` that the file
    /// surely only ever sets to literals, in the `__init__` of the class.
    fn literal_attribute(&self, attribute: Node) -> Option<&'a str> {
        let src = self.src;
        let name = text(attribute.child_by_field_name("attribute")?, src)?;
        let object = attribute.child_by_field_name("object")?;
        if object.kind() != "identifier" || text(object, src)? != instance_name(self.function, src)?
        {
            return None;
        }
        // `__x` has another name outside the class.
        if name.starts_with("__")
            || [
                "__setattr__",
                "__getattr__",
                "__dict__",
                "vars",
                "globals",
                "exec",
            ]
            .iter()
            .any(|word| mentions(src, word))
        {
            return None;
        }
        let mut init = None;
        for stmt in children(self.class.child_by_field_name("body")?) {
            let inner = undecorated(stmt);
            if inner.kind() != "function_definition" {
                let t = text(stmt, src)?;
                if !is_string(stmt) && (mentions(t, name) || mentions(t, "__init__")) {
                    return None;
                }
                continue;
            }
            let method = def_name(inner, src)?;
            if method == name || decorators(stmt, src).iter().any(|d| mentions(d, name)) {
                return None;
            }
            if method == "__init__" && (inner.id() != stmt.id() || init.replace(inner).is_some()) {
                return None;
            }
        }
        let init = init?;
        let instance = instance_name(init, src)?;
        let sets_literal = |target: Node| {
            let own = target
                .child_by_field_name("object")
                .is_some_and(|o| o.kind() == "identifier" && text(o, src) == Some(instance));
            own && nearest_function(target).is_some_and(|f| f.id() == init.id())
                && target.parent().is_some_and(|p| {
                    p.kind() == "assignment"
                        && p.child_by_field_name("left")
                            .is_some_and(|l| l.id() == target.id())
                        && p.child_by_field_name("right").is_some_and(is_literal)
                })
        };
        let mut stores = 0;
        let unsure = any_under(self.root, |n| {
            if n.kind() != "attribute" || !is_target(n) {
                return false;
            }
            match n
                .child_by_field_name("attribute")
                .and_then(|a| text(a, src))
            {
                Some(stored) if stored == name => {
                    stores += 1;
                    !sets_literal(n)
                }
                // Another class or constructor may store anything.
                Some(stored) => matches!(stored, "__class__" | "__init__"),
                None => true,
            }
        });
        (!unsure && stores > 0).then_some(name)
    }
}

/// The first parameter of the method `function`, if it has no other binding
/// there.
fn instance_name<'a>(function: Node, src: &'a str) -> Option<&'a str> {
    let parameters = function.child_by_field_name("parameters")?;
    let first = children(parameters)
        .into_iter()
        .next()
        .filter(|p| p.kind() == "identifier")?;
    let name = text(first, src)?;
    (bindings(function, name, src) == 1).then_some(name)
}

/// Whether `node` is a number, string, bool or container literal. Not `None`,
/// which mostly says that the real value comes from elsewhere.
fn is_literal(node: Node) -> bool {
    match node.kind() {
        "integer"
        | "float"
        | "string"
        | "concatenated_string"
        | "true"
        | "false"
        | "list"
        | "dictionary"
        | "set"
        | "tuple" => true,
        "unary_operator" => node
            .child_by_field_name("argument")
            .is_some_and(|a| matches!(a.kind(), "integer" | "float")),
        _ => false,
    }
}

/// Whether the annotation `node` only names builtin types whose values can't
/// be called.
fn plain_type(root: Node, node: Node, src: &str) -> bool {
    let mut todo = vec![node];
    while let Some(n) = todo.pop() {
        match n.kind() {
            "none" => {}
            "identifier" => {
                let Some(name) = text(n, src) else {
                    return false;
                };
                let builtin = matches!(
                    name,
                    "int" | "str" | "bool" | "float" | "bytes" | "list" | "dict" | "set" | "tuple"
                );
                if !builtin || bindings(root, name, src) > 0 {
                    return false;
                }
            }
            "type" | "union_type" => todo.extend(children(n)),
            // `list[T]`: whatever `T` is, a list can't be called.
            "generic_type" => match children(n).first() {
                Some(outer) => todo.push(*outer),
                None => return false,
            },
            "subscript" => match n.child_by_field_name("value") {
                Some(outer) => todo.push(outer),
                None => return false,
            },
            "binary_operator" if operator(n) == Some("|") => todo.extend(children(n)),
            _ => return false,
        }
    }
    true
}

fn operator(node: Node<'_>) -> Option<&'static str> {
    node.child_by_field_name("operator").map(|o| o.kind())
}

/// The uses in version `v` of `f` that don't fit what the member became, on
/// any receiver, in order. `None` when the version can't be read.
fn uses<'a>(
    files: &[FileAnalysis<'a>],
    f: &FileAnalysis<'a>,
    v: usize,
    changed: &Changed<'_, 'a>,
) -> Option<Vec<Use<'a>>> {
    let src = f.src[v];
    if !mentions(src, changed.name) {
        return Some(Vec::new());
    }
    let tree = f.tree(v)?;
    let root = tree.root_node();
    let mut star = false;
    let mut found = Vec::new();
    walk(&tree, |n| {
        star |= n.kind() == "wildcard_import";
        if n.kind() == "attribute"
            && n.child_by_field_name("attribute")
                .and_then(|a| text(a, src))
                == Some(changed.name)
            && misused(n, &changed.became, src)
        {
            found.push(n);
        }
    });
    if found.is_empty() {
        return Some(Vec::new());
    }
    // Without a scope no receiver is sure.
    let expected_to_fail = mentions(src, "pytestmark") && mentions(src, "xfail");
    let mut scope =
        if star || expected_to_fail || mentions(src, "setattr") || mentions(src, "patch") {
            None
        } else {
            Scope::new(files, f, v, root, changed)
        };
    let mut out = Vec::new();
    for n in found {
        let object = n.child_by_field_name("object")?;
        let call = called(n);
        let direct = matches!(changed.became, Became::Method) && object.kind() == "call";
        let operation = if direct { operation(n) } else { None };
        let harmless = direct && (operation.is_none() || guarded(n, src));
        let mut lacks = "";
        let known = scope.as_mut().is_some_and(|s| match &changed.became {
            Became::Property | Became::Method | Became::ReadOnly => {
                !harmless && s.is_instance(object)
            }
            Became::Instance { old, implicit, new } => call.is_some_and(|call| {
                let Some(Fit::Lacks(parameter)) = fit(new, call, 0, src) else {
                    return false;
                };
                lacks = parameter;
                fit(old, call, *implicit, src) == Some(Fit::Fits) && s.is_class(object)
            }),
        });
        let sure = known && !guarded(n, src);
        out.push(Use {
            place: place(n, src),
            receiver: text(object, src)?,
            sure,
            direct,
            harmless,
            text: text(call.or(operation).unwrap_or(n), src)?,
            line: n.start_position().row + 1,
            lacks,
        });
    }
    Some(out)
}

/// The names of the functions and classes around `node`.
fn place(node: Node, src: &str) -> String {
    let mut out = String::new();
    for n in ancestors(node) {
        if matches!(n.kind(), "function_definition" | "class_definition") {
            out.push_str(def_name(n, src).unwrap_or(""));
            out.push('.');
        }
    }
    out
}

/// The call whose function is the `attribute` node.
fn called(attribute: Node) -> Option<Node> {
    // `Node::parent` ties the result to the tree, not to `attribute`.
    let at = attribute;
    at.parent().filter(|p| {
        p.kind() == "call"
            && p.child_by_field_name("function")
                .is_some_and(|c| c.id() == at.id())
    })
}

/// The expression around the `attribute` node that surely raises if its value
/// is a bound method: an operator that methods lack, or an index into it. Not
/// one that takes any value, such as `==`, or that may not get to it.
fn operation(attribute: Node) -> Option<Node> {
    // `Node::parent` ties the result to the tree, not to `attribute`.
    let mut at = attribute;
    let mut parent = at.parent()?;
    while parent.kind() == "parenthesized_expression" {
        at = parent;
        parent = at.parent()?;
    }
    let is = |field: &str| {
        parent
            .child_by_field_name(field)
            .is_some_and(|c| c.id() == at.id())
    };
    let raises = match parent.kind() {
        // `"%s" % K().size` is fine.
        "binary_operator" => operator(parent)? != "%" || !is("right"),
        "unary_operator" => true,
        "augmented_assignment" => is("right") && operator(parent)? != "%=",
        "subscript" => is("value"),
        "comparison_operator" => match children(parent).as_slice() {
            [_, second] => match parent.child_by_field_name("operators")?.kind() {
                "<" | "<=" | ">" | ">=" => true,
                "in" | "not in" => second.id() == at.id(),
                _ => false,
            },
            // The end of a chain may never run.
            _ => false,
        },
        _ => false,
    };
    raises.then_some(parent)
}

/// Whether the use at the `attribute` node doesn't fit what the member
/// became: a call of a property, a read of a method as if it was a property,
/// a store to a property without a setter, or a call that leaves an instance
/// method short of an argument if its receiver is the class. In doubt about the
/// arguments, it doesn't.
fn misused(attribute: Node, became: &Became, src: &str) -> bool {
    let call = called(attribute);
    match became {
        Became::Property => call.is_some(),
        // A bare `k.size` statement does nothing either way.
        Became::Method => {
            call.is_none()
                && !is_target(attribute)
                && attribute
                    .parent()
                    .is_some_and(|p| p.kind() != "expression_statement")
        }
        Became::Instance { new, .. } => {
            call.is_some_and(|call| fit(new, call, 0, src) != Some(Fit::Fits))
        }
        Became::ReadOnly => binder(attribute).is_some_and(|by| match by.kind() {
            "delete_statement" => false,
            // `k.x: int` stores nothing.
            "assignment" => by.child_by_field_name("right").is_some(),
            _ => true,
        }),
    }
}

/// What `f` calls the class of `changed`: `None` if it doesn't import it, or
/// when that name may mean something else.
fn imported_as<'a>(
    files: &[FileAnalysis<'a>],
    f: &FileAnalysis<'a>,
    v: usize,
    root: Node,
    changed: &Changed<'_, 'a>,
) -> Option<&'a str> {
    let src = f.src[v];
    if !mentions(src, changed.class) {
        return None;
    }
    let mut locals = Vec::new();
    for stmt in children(root) {
        if stmt.kind() != "import_from_statement" {
            continue;
        }
        let Some(module) = stmt.child_by_field_name("module_name") else {
            continue;
        };
        for name in stmt.children_by_field_name("name", &mut stmt.walk()) {
            let (original, local) = match name.kind() {
                "aliased_import" => (
                    name.child_by_field_name("name")?,
                    name.child_by_field_name("alias")?,
                ),
                _ => (name, name),
            };
            if text(original, src) == Some(changed.class)
                && reaches(files, f, changed.home, v, module)
            {
                locals.push(text(local, src)?);
            }
        }
    }
    match locals.as_slice() {
        [local] if bindings(root, local, src) == 1 => Some(local),
        _ => None,
    }
}

/// How `f` reaches the class of `changed` through its module, such as `a.K`:
/// `None` if no top-level `import` names the module, or when its name or the
/// class may mean something else.
fn module_class<'a>(
    files: &[FileAnalysis<'a>],
    f: &FileAnalysis<'a>,
    v: usize,
    root: Node,
    changed: &Changed<'_, 'a>,
) -> Option<String> {
    let src = f.src[v];
    if !changed.through_module || !mentions(src, changed.class) {
        return None;
    }
    let mut locals = Vec::new();
    for stmt in children(root) {
        if stmt.kind() != "import_statement" {
            continue;
        }
        for name in stmt.children_by_field_name("name", &mut stmt.walk()) {
            let (module, local) = match name.kind() {
                "aliased_import" => (
                    name.child_by_field_name("name")?,
                    name.child_by_field_name("alias")?,
                ),
                // `import p.a` binds `p`.
                _ if name.named_child_count() != 1 => continue,
                _ => (name, name),
            };
            if reaches(files, f, changed.home, v, module) {
                locals.push(text(local, src)?);
            }
        }
    }
    match locals.as_slice() {
        [local] if bindings(root, local, src) == 1 => Some(format!("{local}.{}", changed.class)),
        _ => None,
    }
}

/// Whether `module`, the name of a module that `f` imports, is `home` in
/// version `v` and no other file of the merge.
fn reaches<'a>(
    files: &[FileAnalysis<'a>],
    f: &FileAnalysis<'a>,
    home: &FileAnalysis<'a>,
    v: usize,
    module: Node,
) -> bool {
    let paths = f.path.and_then(|p| py_module_paths(module, p, f.src[v]));
    let mut present = files.iter().filter(|m| {
        m.lang == Language::Python
            && !m.src[v].is_empty()
            && m.path
                .is_some_and(|p| paths.iter().flatten().any(|c| c == p))
    });
    match (present.next(), present.next()) {
        (Some(only), None) => std::ptr::eq(only, home),
        _ => false,
    }
}

/// What the names in one version of a file mean.
struct Scope<'t, 'a> {
    src: &'a str,
    root: Node<'t>,
    /// What the file calls the class, if it has a name for it.
    local: Option<&'a str>,
    /// The class through its module, such as `a.K` (see [`module_class`]).
    module_class: Option<String>,
    /// The class itself, in its own file.
    class: Option<Node<'t>>,
    constructs: bool,
    /// [`Changed::direct`].
    direct: bool,
    /// [`holds_instance`](Self::holds_instance) by function and name.
    known: HashMap<(usize, &'a str), bool>,
    /// [`module_instance`](Self::module_instance) by name.
    known_in_module: HashMap<&'a str, Option<usize>>,
}

impl<'t, 'a> Scope<'t, 'a> {
    /// The scope of version `v` of `f`; `None` when it can't name the class.
    fn new(
        files: &[FileAnalysis<'a>],
        f: &FileAnalysis<'a>,
        v: usize,
        root: Node<'t>,
        changed: &Changed<'_, 'a>,
    ) -> Option<Self> {
        let src = f.src[v];
        let (local, module_class, class) = if std::ptr::eq(f, changed.home) {
            let (_, class) = find_class(root, src, changed.class)?;
            (Some(changed.class), None, Some(class))
        } else {
            let local = imported_as(files, f, v, root, changed);
            let module_class = module_class(files, f, v, root, changed);
            if local.is_none() && module_class.is_none() {
                return None;
            }
            (local, module_class, None)
        };
        Some(Scope {
            src,
            root,
            local,
            module_class,
            class,
            constructs: changed.constructs[v],
            direct: changed.direct,
            known: HashMap::new(),
            known_in_module: HashMap::new(),
        })
    }

    /// Whether the expression `object` surely is an instance of the class.
    fn is_instance(&mut self, object: Node<'t>) -> bool {
        if object.kind() == "call" {
            return self.direct
                && object
                    .child_by_field_name("function")
                    .is_some_and(|c| self.is_class(c))
                // In a function, `guarded` looks for such tests.
                && (running_function(object).is_some() || !tests_values(self.src));
        }
        if object.kind() != "identifier" {
            return false;
        }
        let Some(name) = text(object, self.src) else {
            return false;
        };
        let Some(function) = running_function(object) else {
            // Default values, class bodies and annotations are unsure.
            let outside = |n: Node| {
                matches!(
                    n.kind(),
                    "function_definition" | "class_definition" | "type"
                )
            };
            if ancestors(object).any(outside) {
                return false;
            }
            let bound = match self.known_in_module.get(name) {
                Some(&bound) => bound,
                None => {
                    let bound = self.module_instance(name);
                    self.known_in_module.insert(name, bound);
                    bound
                }
            };
            return bound.is_some_and(|end| end <= object.start_byte());
        };
        if let Some(&known) = self.known.get(&(function.id(), name)) {
            return known;
        }
        let holds = self.holds_instance(function, name);
        self.known.insert((function.id(), name), holds);
        holds
    }

    /// Where the only binding of `name` in the file ends, if it is a statement
    /// `name = K(..)` at the top level and nothing in the file tests what a
    /// value is.
    fn module_instance(&self, name: &str) -> Option<usize> {
        let src = self.src;
        if !self.constructs || tests_values(src) || bindings(self.root, name, src) != 1 {
            return None;
        }
        children(self.root)
            .into_iter()
            .filter(|s| s.kind() == "expression_statement")
            .find(|s| {
                s.named_child(0).is_some_and(|a| {
                    a.kind() == "assignment"
                        && a.child_by_field_name("left")
                            .is_some_and(|l| text(l, src) == Some(name))
                        && a.child_by_field_name("right")
                            .is_some_and(|r| self.is_construction(r))
                })
            })
            .map(|s| s.end_byte())
    }

    /// Whether `node` is a call `K(..)`.
    fn is_construction(&self, node: Node) -> bool {
        node.kind() == "call"
            && node
                .child_by_field_name("function")
                .is_some_and(|c| self.is_local(c))
    }

    /// Whether `node` is the name that the file has for the class.
    fn is_local(&self, node: Node) -> bool {
        self.local
            .is_some_and(|local| text(node, self.src) == Some(local))
    }

    /// Whether the expression `object` surely is the class itself. Its name,
    /// or that of its module, has no other binding in the file.
    fn is_class(&self, object: Node) -> bool {
        let named = match object.kind() {
            "identifier" => self.is_local(object),
            "attribute" => self
                .module_class
                .as_deref()
                .is_some_and(|class| text(object, self.src) == Some(class)),
            _ => false,
        };
        named
            // An annotation may never run.
            && !ancestors(object).any(|n| n.kind() == "type")
            // The name is bound once the class statement is done.
            && self.class.map_or(true, |class| {
                object.start_byte() >= class.end_byte() || running_function(object).is_some()
            })
    }

    /// Whether the one binding of `name` in `function` makes it an instance.
    fn holds_instance(&self, function: Node, name: &str) -> bool {
        let src = self.src;
        let mut binding = None;
        let several = any_under(function, |n| {
            n.kind() == "identifier"
                && text(n, src) == Some(name)
                && binds(n)
                && binding.replace(n).is_some()
        });
        let (false, Some(binding)) = (several, binding) else {
            return false;
        };
        let Some(parent) = binding.parent() else {
            return false;
        };
        let own_parameter = |p: Node| {
            p.parent().map(|n| n.id()) == function.child_by_field_name("parameters").map(|n| n.id())
        };
        match parent.kind() {
            "typed_parameter" | "typed_default_parameter" if own_parameter(parent) => {
                parent.child_by_field_name("type").is_some_and(|t| {
                    matches!(children(t).as_slice(), [only] if only.kind() == "identifier")
                        && self.is_local(t)
                })
            }
            "parameters" if own_parameter(binding) => {
                children(parent).first().map(|p| p.id()) == Some(binding.id())
                    && self.is_method(function)
            }
            "assignment" => {
                self.constructs
                    && parent
                        .parent()
                        .is_some_and(|s| s.kind() == "expression_statement")
                    && ancestors(parent)
                        .find(|n| matches!(n.kind(), "function_definition" | "class_definition"))
                        .is_some_and(|n| n.id() == function.id())
                    && parent
                        .child_by_field_name("right")
                        .is_some_and(|r| self.is_construction(r))
            }
            _ => false,
        }
    }

    /// Whether `function` is a method of the class that gets the instance.
    fn is_method(&self, function: Node) -> bool {
        let Some(class) = self.class else {
            return false;
        };
        let outer = match function.parent() {
            Some(p) if p.kind() == "decorated_definition" => p,
            _ => function,
        };
        outer.parent().map(|b| b.id()) == class.child_by_field_name("body").map(|b| b.id())
            && decorators(outer, self.src)
                .iter()
                .all(|d| matches!(*d, "property"))
            // Class methods without a decorator.
            && !matches!(
                def_name(function, self.src),
                None | Some("__init_subclass__" | "__class_getitem__")
            )
    }
}

/// Whether the file may test what a value is, or change its globals unseen.
fn tests_values(src: &str) -> bool {
    let tests = [
        "callable",
        "hasattr",
        "getattr",
        "isinstance",
        "issubclass",
        "globals",
        "exec",
    ];
    src.contains("type(") || tests.iter().any(|word| mentions(src, word))
}

fn nearest_function(node: Node) -> Option<Node> {
    // `Node::parent` ties the result to the tree, not to `node`.
    let mut at = node;
    while let Some(parent) = at.parent() {
        if parent.kind() == "function_definition" {
            return Some(parent);
        }
        at = parent;
    }
    None
}

/// The innermost function around `node`, if its body has `node`: a default
/// value and an annotation run outside.
fn running_function(node: Node) -> Option<Node> {
    let at = node;
    nearest_function(at).filter(|f| {
        f.child_by_field_name("body")
            .is_some_and(|b| b.start_byte() <= at.start_byte() && at.end_byte() <= b.end_byte())
    })
}

/// Whether the code around `node` expects that the use may fail, or tests
/// what it got.
fn guarded(node: Node, src: &str) -> bool {
    let names = |n: Node, words: &[&str]| {
        text(n, src).map_or(true, |t| words.iter().any(|w| mentions(t, w)))
    };
    ancestors(node).any(|n| match n.kind() {
        "try_statement" => children(n)
            .iter()
            .any(|c| matches!(c.kind(), "except_clause" | "except_group_clause")),
        // Also `assertRaises` and `assertRaisesRegex`.
        "with_statement" => text(n, src).map_or(true, |t| {
            ["raises", "Raises", "suppress"]
                .iter()
                .any(|w| t.contains(w))
        }),
        // It may be what `assertRaises` calls, or never run.
        "lambda" => true,
        "decorated_definition" => children(n)
            .into_iter()
            .filter(|d| d.kind() == "decorator")
            .any(|d| {
                text(d, src).map_or(true, |t| {
                    ["xfail", "aises", "expectedFailure"]
                        .iter()
                        .any(|w| t.contains(w))
                })
            }),
        // An `if` matters outside a function.
        "function_definition" | "if_statement" | "conditional_expression" => {
            names(
                n,
                &["callable", "hasattr", "getattr", "isinstance", "issubclass"],
            ) || text(n, src).map_or(true, |t| t.contains("type("))
        }
        _ => false,
    })
}

/// Whether the merged text of `f` may assign to an attribute called `name`.
fn may_store(f: &FileAnalysis, name: &str) -> bool {
    let src = f.src[MERGED];
    if f.lang != Language::Python || !mentions(src, name) {
        return false;
    }
    if ["setattr", "patch", "__dict__"]
        .iter()
        .any(|word| mentions(src, word))
    {
        return true;
    }
    let Some(tree) = f.tree(MERGED).filter(|_| f.tree_ok(MERGED)) else {
        return true;
    };
    any_under(tree.root_node(), |n| {
        n.kind() == "attribute"
            && n.child_by_field_name("attribute")
                .and_then(|a| text(a, src))
                == Some(name)
            && is_target(n)
    })
}

/// Whether the merged text of `f` may replace the property `name` of `class`,
/// or the class, other than by a store that [`uses`] finds.
fn may_replace(f: &FileAnalysis, class: &str, name: &str) -> bool {
    let src = f.src[MERGED];
    let named = mentions(src, name);
    if f.lang != Language::Python || !named && !mentions(src, class) {
        return false;
    }
    if ["setattr", "__setattr__", "patch", "__dict__"]
        .iter()
        .any(|word| mentions(src, word))
        || may_store(f, class)
        || !readable(f) && may_store(f, name)
    {
        return true;
    }
    if !named {
        return false;
    }
    let Some(tree) = f.tree(MERGED).filter(|_| f.tree_ok(MERGED)) else {
        return true;
    };
    any_under(tree.root_node(), |n| {
        n.kind() == "attribute"
            && n.child_by_field_name("attribute")
                .and_then(|a| text(a, src))
                == Some(name)
            && binder(n).is_some_and(|by| by.kind() == "delete_statement")
    })
}

/// Whether the merged text of `f` may set an attribute called `name`, also on
/// one instance through `object.__setattr__(k, ..)` or `vars(k)`.
fn may_store_unseen(f: &FileAnalysis, name: &str) -> bool {
    let src = f.src[MERGED];
    may_store(f, name)
        || f.lang == Language::Python
            && mentions(src, name)
            && ["__setattr__", "vars"]
                .iter()
                .any(|word| mentions(src, word))
}

/// Whether a subclass of `owner` (the class at `class` of `home`) in the
/// merged files may override its member `name`: some class lists `owner` as a
/// base, and some other class binds `name`, not necessarily the same one
/// (`class E(Mixin, D)`).
fn overridden<'a>(
    files: &[FileAnalysis<'a>],
    home: &FileAnalysis<'a>,
    class: &Range<usize>,
    owner: &str,
    name: &str,
) -> bool {
    let mut subclassed = false;
    let mut bound = false;
    for f in files.iter().filter(|f| f.lang == Language::Python) {
        let src = f.src[MERGED];
        if !mentions(src, owner) && !mentions(src, name) {
            continue;
        }
        let Some(tree) = f.tree(MERGED).filter(|_| f.tree_ok(MERGED)) else {
            return true;
        };
        walk(&tree, |n| match n.kind() {
            "class_definition" => {
                subclassed |= n
                    .child_by_field_name("superclasses")
                    .and_then(|b| text(b, src))
                    .is_some_and(|b| mentions(b, owner));
                let itself = std::ptr::eq(f, home) && n.byte_range() == *class;
                bound |= !itself && may_define(n, src, name);
            }
            // A subclass may list it under the other name.
            "aliased_import" => {
                subclassed |= text(n, src).is_some_and(|t| mentions(t, owner));
            }
            _ => {}
        });
    }
    subclassed && bound
}

/// Whether a statement in the body of `class` may bind `name`.
fn may_define(class: Node, src: &str, name: &str) -> bool {
    class.child_by_field_name("body").map_or(true, |body| {
        children(body).into_iter().any(|stmt| {
            let def = undecorated(stmt);
            if def.kind() == "function_definition" {
                def_name(def, src) == Some(name)
            } else {
                !is_string(stmt) && text(stmt, src).map_or(true, |t| mentions(t, name))
            }
        })
    })
}

/// How often `name` is bound under `root`, in any scope.
fn bindings(root: Node, name: &str, src: &str) -> usize {
    let mut count = 0;
    any_under(root, |n| {
        if n.kind() == "identifier" && text(n, src) == Some(name) && binds(n) {
            count += 1;
        }
        false
    });
    count
}

/// Whether `found` holds for `node` or a node under it.
fn any_under<'t>(node: Node<'t>, mut found: impl FnMut(Node<'t>) -> bool) -> bool {
    let mut c = node.walk();
    loop {
        if found(c.node()) {
            return true;
        }
        if c.goto_first_child() {
            continue;
        }
        while !c.goto_next_sibling() {
            if !c.goto_parent() {
                return false;
            }
        }
    }
}

/// Whether a statement assigns to `node` or deletes it.
fn is_target(node: Node) -> bool {
    binder(node).is_some()
}

/// The statement or clause that assigns to `node` or deletes it.
fn binder(node: Node) -> Option<Node> {
    // `Node::parent` ties the result to the tree, not to `node`.
    let mut at = node;
    while let Some(parent) = at.parent() {
        match parent.kind() {
            "pattern_list"
            | "tuple_pattern"
            | "list_pattern"
            | "list_splat_pattern"
            | "expression_list"
            | "tuple"
            | "list"
            | "parenthesized_expression" => at = parent,
            "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => {
                return parent
                    .child_by_field_name("left")
                    .is_some_and(|left| left.id() == at.id())
                    .then_some(parent);
            }
            "delete_statement" | "as_pattern_target" => return Some(parent),
            _ => return None,
        }
    }
    None
}

/// Whether the `identifier` node `name` is bound there: by a statement, as a
/// parameter, by a pattern or as a type parameter. In doubt, it is.
fn binds(name: Node) -> bool {
    let Some(parent) = name.parent() else {
        return true;
    };
    let is = |n: Option<Node>| n.is_some_and(|n| n.id() == name.id());
    match parent.kind() {
        // Imports and `case` patterns.
        "dotted_name" | "aliased_import" | "splat_pattern" => true,
        "global_statement" | "nonlocal_statement" => true,
        "parameters" | "lambda_parameters" | "typed_parameter" => true,
        "list_splat_pattern" | "dictionary_splat_pattern" => true,
        "tuple_pattern" | "list_pattern" | "pattern_list" => true,
        "default_parameter"
        | "typed_default_parameter"
        | "named_expression"
        | "function_definition"
        | "class_definition" => is(parent.child_by_field_name("name")),
        // `case .. as k`; for `with k as x`, `x` is an `as_pattern_target`.
        "as_pattern" => !is(parent.named_child(0)),
        "splat_type" | "constrained_type" => true,
        "type" => parent.parent().is_some_and(|p| match p.kind() {
            "constrained_type" => true,
            "type_alias_statement" => p
                .child_by_field_name("left")
                .is_some_and(|l| l.id() == parent.id()),
            // Also the `[K]` of `list[K]`, which binds nothing.
            "type_parameter" => p
                .parent()
                .is_some_and(|d| matches!(d.kind(), "function_definition" | "class_definition")),
            _ => false,
        }),
        _ => is_target(name),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    const USER: &str = "from a import K\n\n\ndef use(k: K):\n    return k.size()\n";

    /// The most source bytes re-parsed at once by [`run`] when `a.py` went
    /// from `old` to `new`, `b.py` from `before` to `user` on the other side
    /// and every tree was dropped, and its findings.
    fn cost_of(old: &str, new: &str, before: &str, user: &str) -> (usize, usize) {
        let a = ("a.py", old, new, old, new);
        let b = ("b.py", before, before, user, user);
        let files: Vec<_> = [a, b]
            .into_iter()
            .map(|(path, base, ours, theirs, merged)| {
                let f = FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged,
                };
                analyze_file(&f, false).expect("it parses")
            })
            .collect();
        let mut out = Vec::new();
        let peak = reparsed::peak_of(|| run(&files, &[], &mut out));
        (peak, out.len())
    }

    /// [`cost_of`] with [`USER`].
    fn cost(old: &str, new: &str, before: &str) -> (usize, usize) {
        cost_of(old, new, before, USER)
    }

    #[test]
    fn reads_no_tree_without_a_change_of_kind() {
        let method = "class K:\n    def size(self):\n        return 1\n";
        let property = "class K:\n    @property\n    def size(self):\n        return 1\n";
        assert_eq!(cost(method, &method.replace('1', "2"), ""), (0, 0));
        assert_eq!(cost(property, &property.replace('1', "2"), ""), (0, 0));
        for decorator in ["classmethod", "staticmethod"] {
            let on_class = property.replace("property", decorator);
            assert_eq!(cost(&on_class, &on_class.replace('1', "2"), ""), (0, 0));
        }
        // The other side changed no file with a use.
        assert_eq!(cost(method, property, USER), (0, 0));
        // One tree at a time when there is one.
        assert_eq!(cost(method, property, ""), (property.len(), 1));
        // Nor do the proofs for `len(..)` and `self._size` read more.
        let init = "class K:\n    def __init__(self):\n        self._size = 1\n\n";
        for body in ["len(self.x)", "self._size"] {
            let member = |of: &str| {
                of.replace("class K:\n", init)
                    .replace("return 1", &format!("return {body}"))
            };
            let (method, property) = (member(method), member(property));
            for text in [&method, &property] {
                let edited = text.replace("= 1", "= 2");
                assert_eq!(cost(text, &edited, ""), (0, 0), "{body}");
            }
            let found = (property.len(), 1);
            assert_eq!(cost(&method, &property, ""), found, "{body}");
        }
    }

    #[test]
    fn reads_one_tree_at_a_time_for_a_call_through_the_module() {
        let user = "import a\n\nx = a.K.make(1)\n";
        let old = "class K:\n    @classmethod\n    def make(cls, n):\n        return n\n";
        let new = "class K:\n    def make(self, n):\n        return n\n";
        let body = old.replace("return n", "return 2");
        assert_eq!(cost_of(old, &body, "", user), (0, 0));
        // The other side changed no file with a use.
        assert_eq!(cost_of(old, new, user, user), (0, 0));
        assert_eq!(cost_of(old, new, "", user), (old.len(), 1));
    }

    #[test]
    fn reads_one_tree_at_a_time_for_a_call_on_a_new_instance() {
        let user = "import a\n\nx = a.K().size()\n";
        let method = "class K:\n    def size(self):\n        return 1\n";
        let property = "class K:\n    @property\n    def size(self):\n        return 1\n";
        assert_eq!(cost_of(method, &method.replace('1', "2"), "", user), (0, 0));
        // The other side changed no file with a use.
        assert_eq!(cost_of(method, property, user, user), (0, 0));
        let found = (property.len(), 1);
        assert_eq!(cost_of(method, property, "", user), found);
    }

    #[test]
    fn reads_one_tree_at_a_time_for_a_removed_setter() {
        let user = "from a import K\n\nk = K()\nk.x = 2\n";
        let new = "class K:\n    @property\n    def x(self):\n        return 1\n";
        let old = format!("{new}\n    @x.setter\n    def x(self, v):\n        pass\n");
        // Only the getter's body.
        assert_eq!(cost_of(&old, &old.replace('1', "2"), "", user), (0, 0));
        // The other side changed no file with a use.
        assert_eq!(cost_of(&old, new, user, user), (0, 0));
        assert_eq!(cost_of(&old, new, "", user), (old.len(), 1));
    }

    #[test]
    fn reads_one_tree_at_a_time_for_a_read_on_a_new_instance() {
        let user = "import a\n\nx = a.K().size + 1\n";
        let method = "class K:\n    def size(self):\n        return 1\n";
        let property = "class K:\n    @property\n    def size(self):\n        return 1\n";
        let edited = property.replace('1', "2");
        assert_eq!(cost_of(property, &edited, "", user), (0, 0));
        // The other side changed no file with a use.
        assert_eq!(cost_of(property, method, user, user), (0, 0));
        let found = (property.len(), 1);
        assert_eq!(cost_of(property, method, "", user), found);
    }
}
