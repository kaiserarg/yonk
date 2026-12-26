//! A Java local, parameter or field one side makes `final` while the other
//! adds an assignment to it: the texts merge clean, and the merged code does
//! not compile (bead yonk-dou28).
//!
//! Names are resolved by scope within one version. A write is bad when the
//! innermost binding of its name is `final` and no rule of the language could
//! allow the write there. A name is reported when the merged file has a bad
//! write and base and both sides have none. Every doubt means no finding.
//!
//! A write through a variable, `k.n = 2`, `k.n++` or `this.k.n = 2`, is
//! reported in any file of the merge, the class's own too ([`other_files`],
//! beads yonk-1lp83.111 and yonk-1lp83.169), when the type of `k` is exactly
//! the top-level class `K` whose field `n` became `final`:
//!
//! - `k` is a parameter, a local, a `for` variable or a field of the class
//!   around the write, declared as `K k`, or a local `var k = new K(..)`
//!   without a class body;
//! - one name can mean many classes, so `K` must be declared once in the
//!   merge's Java files, no file that can't be analyzed (Kotlin, a syntax error)
//!   may mention it, and the writing file must be in its package and directory,
//!   or import it by name within the same source tree;
//! - `k` may also be declared by the full name, `p.K k` (bead
//!   yonk-1lp83.269), whatever the file imports, if both files are in one source
//!   tree. The first name of the package must be no type, variable or single
//!   import of the writing file, and no type another file of the merge declares;
//! - a `private` field counts only for writes inside its own class.
//!
//! There is one finding for each writing file and field, and none if the side
//! that made the field `final` still writes it.
//!
//! An override of a method `m` of such a class `K` that became `final` is
//! reported too, in any file of the merge (bead yonk-1lp83.308): in a class
//! body, `new K() { void m() {} }`, or in a `class B extends K`. The same rules
//! say what `K` means. The method must have the same parameter and return types
//! as written, and those names must mean the same in both files. `modifiers_java`
//! has a rule for this as well, which leaves out a class of the default package
//! used in another file and a declaration it can't tell from the changed lines,
//! such as `class K { void m() { } }` on one line. What it reports is not
//! reported here again.
//!
//! Not seen, on purpose:
//!
//! - an override in a subclass of a subclass of `K`, in `new p.K() {}` or
//!   `extends p.K`, or of a method of a nested `K`;
//! - an override with a varargs, generic, annotated or dotted parameter type or
//!   its own type parameters, with a narrower return type, or with a `throws`
//!   that differs from the method's;
//! - an override that names any type but a primitive in its signature, if it is
//!   in another package, `K` has a supertype or the subclass has an interface;
//! - an override inside another class with a supertype, which may bring its own
//!   `K`, and one whose name is on another line than its `(`;
//! - a method whose `final` is on another line than its name, and a static method,
//!   which another may only hide;
//! - a write through `K.n`, a call, `(k).n`, a longer chain (`this.a.k.n`,
//!   `U.this.k.n`) or a record component;
//! - a write through a variable of type `K[]`, `K<..>`, `p.K[]`, `p.K<..>` or
//!   `p.K.In`, a `var` with any other value (`new p.K()` too), or Lombok's `val`;
//! - a type `p.K` with a space, comment or annotation inside, or where `p` may
//!   mean something else. A class named `p` that only an unchanged file declares,
//!   in the same package or behind an `import x.*`, can't be seen: the check then
//!   takes `p` for the package;
//! - a write through a variable inside a class with a supertype, which may
//!   bring its own `K`, or in a class nested in the scope of `k` (so also when
//!   `k` is a field of an outer class), which may inherit a field `k`;
//! - a field of a nested class or an interface, or of a class with Lombok's
//!   `@Value` or `@FieldDefaults`;
//! - a class known by `import p.*` only, or in another source tree (a test of a
//!   main class);
//! - what a file the merge did not change declares or writes;
//! - a write `t = 1` of a field in a nested or anonymous class, which may
//!   inherit a field of that name, or in a constructor or initializer, which
//!   may set a blank `final`;
//! - a second write of a local declared without a value, as that takes flow
//!   analysis;
//! - a write in a lambda or class to a local around it, which never compiled;
//! - a varargs parameter, a `try` resource and a pattern variable;
//! - a declaration or write split over lines, if its name is on another line
//!   than `final` or the operator.
//!
//! The kind is [`FindingKind::MissingField`], the one for code out of step
//! with a changed declaration: the merge acts on a `BrokenReference` as if the
//! name were gone, and `--fix` on an `ArityMismatch`.
//!
//! # Cost
//!
//! Without a new `final` on one side and, on the other, a new write of that name,
//! a new `name(` that is no call `k.name(`, or a new `extends` in a file with a
//! `name(`, only changed lines are compared: nothing is parsed or walked. With
//! both, the versions of those files are walked once each, whichever rule asks
//! for them, and other files only if they mention the class. `modifiers_java`
//! runs a second time only when an override is about to be reported.

use super::{
    mentions, node_field, unwrapped, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE,
    MERGED, OURS, THEIRS,
};
use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// A name with more bindings times writes than this (generated code) is not
/// looked at.
const MAX_LOOKUPS: usize = 1_000_000;
/// The longest write a message quotes, in characters.
const MAX_SNIPPET: usize = 60;

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(all_files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let files: Vec<&FileAnalysis> = all_files
        .iter()
        .filter(|f| f.lang.name() == "java")
        .collect();
    let scans: Vec<Scans> = files.iter().map(|_| Scans::default()).collect();
    let start = out.len();
    for (&f, scans) in files.iter().zip(&scans) {
        // A merge that took one side whole added nothing of its own.
        if f.src[MERGED] == f.src[OURS]
            || f.src[MERGED] == f.src[THEIRS]
            || !(0..4).all(|v| f.tree_ok(v))
        {
            continue;
        }
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let other = side.other().version();
            let names = candidates(f.src[BASE], f.src[side.version()], f.src[other]);
            if !names.is_empty() {
                check_side(f, side, &names, scans, out);
            }
        }
    }
    let reported = start..out.len();
    other_files(all_files, &files, &scans, opaque, reported, out);
}

/// The versions of one file scanned so far; `None` inside for one that can't
/// be read.
type Scans<'a> = [OnceCell<Option<Scan<'a>>>; 4];

/// What version `v` of `f` binds and writes; `None` if it can't be read.
fn scanned<'s, 'a>(f: &FileAnalysis<'a>, scans: &'s Scans<'a>, v: usize) -> Option<&'s Scan<'a>> {
    // An equal text is walked once.
    let v = (0..v).find(|&u| f.src[u] == f.src[v]).unwrap_or(v);
    let read = || f.tree_ok(v).then(|| Some(scan(&*f.tree(v)?, f.src[v])))?;
    scans.get(v)?.get_or_init(read).as_ref()
}

/// Report the writes to those of `names` that `side` made `final` in `f`.
fn check_side<'a>(
    f: &FileAnalysis<'a>,
    side: MergeSide,
    names: &BTreeSet<&str>,
    scans: &Scans<'a>,
    out: &mut Vec<Finding>,
) -> Option<()> {
    let get = |v: usize| scanned(f, scans, v);
    let (base, x) = (get(BASE)?, get(side.version())?);
    for &name in names {
        let (in_base, in_x) = (base.counts(name), x.counts(name));
        if in_x.constant <= in_base.constant || in_x.mutable >= in_base.mutable {
            continue;
        }
        let (y, merged) = (get(side.other().version())?, get(MERGED)?);
        if y.counts(name).mutable < in_base.mutable {
            continue;
        }
        let Some(bad) = merged.bad_writes(name).filter(|bad| !bad.is_empty()) else {
            continue;
        };
        let sound = |s: &Scan| s.bad_writes(name).is_some_and(|bad| bad.is_empty());
        if ![base, x, y].into_iter().all(sound) {
            continue;
        }
        let count = |s: &Scan, text: &str| {
            let same = |w: &&Write| w.name == name && w.text == text;
            s.writes.iter().filter(same).count()
        };
        let Some(write) = bad
            .into_iter()
            .find(|w| count(y, w.text) > count(base, w.text))
        else {
            continue;
        };
        out.push(Finding {
            path: f.path.map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: name.to_string(),
            side: Some(side),
            message: format!(
                "{} made `{name}` final, but {} added `{}`",
                side.name(),
                side.other().name(),
                snippet(write.text)
            ),
        });
    }
    Some(())
}

/// Report the writes `k.n = ..` one side adds in a file when the other made the
/// field `n` of `k`'s class `final`, in another file or the same one, and the
/// overrides it adds of a method the other made `final`.
/// `reported` are the findings in `out` about writes `n = ..`.
fn other_files<'a>(
    all_files: &[FileAnalysis<'a>],
    files: &[&FileAnalysis<'a>],
    scans: &[Scans<'a>],
    opaque: &[&str],
    reported: Range<usize>,
    out: &mut Vec<Finding>,
) {
    let readable = || {
        let each = files.iter().enumerate();
        each.filter(|(_, f)| (0..4).all(|v| f.tree_ok(v)))
    };
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let made: Vec<(usize, BTreeSet<&str>)> = readable()
            .map(|(i, f)| (i, made_final(f.src[BASE], f.src[side.version()])))
            .filter(|(_, names)| !names.is_empty())
            .collect();
        let all: BTreeSet<&str> = made.iter().flat_map(|(_, names)| names).copied().collect();
        if all.is_empty() {
            continue;
        }
        let other = side.other().version();
        let wrote: Vec<(usize, BTreeSet<&str>)> = readable()
            .map(|(i, f)| (i, wrote_member(&all, f.src[BASE], f.src[other])))
            .filter(|(_, names)| !names.is_empty())
            .collect();
        let overrode: Vec<(usize, BTreeSet<&str>)> = readable()
            .map(|(i, f)| (i, wrote_override(&all, f.src[BASE], f.src[other])))
            .filter(|(_, names)| !names.is_empty())
            .collect();
        if wrote.is_empty() && overrode.is_empty() {
            continue;
        }
        let users = |added: &[(usize, BTreeSet<&str>)], name: &str| -> Vec<usize> {
            let users = added.iter().filter(|(_, names)| names.contains(name));
            users.map(|(i, _)| *i).collect()
        };
        let merge = Merge {
            all_files,
            files,
            scans,
            opaque,
            side,
            reported: reported.clone(),
            modifiers: OnceCell::new(),
        };
        for (home, names) in &made {
            for &name in names {
                let writers = users(&wrote, name);
                if !writers.is_empty() {
                    merge.check_field(*home, name, &writers, out);
                }
                let overriders = users(&overrode, name);
                if !overriders.is_empty() {
                    merge.check_method(*home, name, &overriders, out);
                }
            }
        }
    }
}

/// The Java files of a merge in which `side` may have made a field or method
/// `final`.
struct Merge<'m, 'a> {
    /// The files of every language.
    all_files: &'m [FileAnalysis<'a>],
    files: &'m [&'m FileAnalysis<'a>],
    /// Those of each of `files`.
    scans: &'m [Scans<'a>],
    opaque: &'m [&'m str],
    side: MergeSide,
    /// The findings about writes `n = ..` in the file of the field.
    reported: Range<usize>,
    /// What `modifiers_java` reports, once asked for.
    modifiers: OnceCell<Vec<Finding>>,
}

/// A field or method `side` made `final`, of a top-level class.
struct Target<'t> {
    /// The file that declares the class.
    home: usize,
    path: &'t str,
    package: &'t str,
    class: &'t str,
    /// `package.class`.
    full: String,
    name: &'t str,
    /// Code in other packages may use it.
    public: bool,
    /// Only code in its own class may use it.
    private: bool,
}

/// A method `side` made `final`.
struct MethodTarget<'t, 'a> {
    target: Target<'t>,
    method: &'t Method<'a>,
    /// Who can see it, in the version where most can.
    vis: Vis,
    /// Its class has a supertype in some version.
    inherits: bool,
}

impl<'a> Merge<'_, 'a> {
    /// What version `v` of a file binds and writes; `None` if it can't be read.
    fn scan(&self, file: usize, v: usize) -> Option<&Scan<'a>> {
        scanned(self.files.get(file)?, self.scans.get(file)?, v)
    }

    /// Report the new writes in `users` to a field `name` that `side` made
    /// `final` in the file `home`.
    fn check_field(
        &self,
        home: usize,
        name: &str,
        users: &[usize],
        out: &mut Vec<Finding>,
    ) -> Option<()> {
        let x = self.scan(home, self.side.version())?;
        // One finding for each file and field: `n = 2` may have one already.
        let path = self.files.get(home)?.path;
        let done = out.get(self.reported.clone()).is_some_and(|found| {
            let same = |f: &Finding| {
                f.symbol == name && f.side == Some(self.side) && f.path.as_deref() == path
            };
            found.iter().any(same)
        });
        for field in x.fields.iter().filter(|f| f.name == name && f.constant) {
            let Some(target) = self.target(home, field.class, name) else {
                continue;
            };
            let writes: Vec<(usize, &str)> = users
                .iter()
                .filter(|&&user| !(done && user == home))
                .filter_map(|&user| Some((user, self.added_write(user, &target)?)))
                .collect();
            if writes.is_empty() || !self.is_certain(&target) {
                continue;
            }
            let (by, other) = (self.side.name(), self.side.other().name());
            for (user, write) in writes {
                out.push(Finding {
                    path: self.files.get(user)?.path.map(str::to_string),
                    kind: FindingKind::MissingField,
                    symbol: name.to_string(),
                    side: Some(self.side),
                    message: format!(
                        "{by} made `{}.{name}` final, but {other} added `{}`",
                        target.class,
                        snippet(write)
                    ),
                });
            }
        }
        Some(())
    }

    /// The field `class.name` of the file `home`, if only `side` made it
    /// `final`.
    fn target<'t>(&'t self, home: usize, class: &'t str, name: &'t str) -> Option<Target<'t>> {
        let (x, y) = (self.side.version(), self.side.other().version());
        let package = self.scan(home, BASE)?.package.as_str();
        for v in 0..4 {
            let scan = self.scan(home, v)?;
            let constant = v == x || v == MERGED;
            if scan.package != package || scan.field(class, name)?.constant != constant {
                return None;
            }
        }
        let field = self.scan(home, y)?.field(class, name)?;
        Some(Target {
            home,
            path: self.files.get(home)?.path.unwrap_or_default(),
            package,
            class,
            full: format!("{package}.{class}"),
            name,
            public: field.public,
            private: field.private,
        })
    }

    /// The first write to `target` in the file `user` that the other side
    /// added and the merge has.
    fn added_write(&self, user: usize, target: &Target) -> Option<&'a str> {
        let y = self.side.other().version();
        let f = self.files.get(user)?;
        let at_home = user == target.home;
        if !mentions(f.src[y], target.class) || (target.private && !at_home) {
            return None;
        }
        let path = f.path.unwrap_or_default();
        for v in 0..4 {
            // At home, `target` found the class to be the only type of its name.
            if !at_home && self.scan(user, v)?.types.contains(&target.class) {
                return None;
            }
        }
        let (base, y, merged) = (
            self.scan(user, BASE)?,
            self.scan(user, y)?,
            self.scan(user, MERGED)?,
        );
        let mut types = Vec::new();
        if y.knows(path, target) && merged.knows(path, target) {
            types.push(target.class);
        }
        if y.knows_full(path, target)
            && merged.knows_full(path, target)
            && !self.declares_type(first_part(target.package))
        {
            types.push(&target.full);
        }
        if types.is_empty() {
            return None;
        }
        let old = |text: &str| {
            let same = |w: &&FarWrite| w.name == target.name && w.text == text;
            base.far.iter().filter(same).count()
        };
        let writes = |scan: &Scan<'a>| -> Option<Vec<&'a str>> {
            let mut writes = scan.writes_to(&types, target.name, true)?;
            if target.private {
                // Elsewhere in the file it never compiled.
                let class = &scan.field(target.class, target.name)?.range;
                writes.retain(|w| class.contains(&w.at));
            }
            Some(writes.iter().map(|w| w.text).collect())
        };
        let new = writes(y)?;
        let added = |text: &str| new.iter().filter(|w| **w == text).count() > old(text);
        writes(merged)?.into_iter().find(|text| added(text))
    }

    /// Report the new overrides in `users` of a method `name` that `side` made
    /// `final` in the file `home`.
    fn check_method(
        &self,
        home: usize,
        name: &str,
        users: &[usize],
        out: &mut Vec<Finding>,
    ) -> Option<()> {
        let x = self.scan(home, self.side.version())?;
        let made = |m: &&ClassMethod| m.method.name == name && m.method.constant;
        for method in x.methods.iter().filter(made) {
            let Some(target) = self.method_target(home, method) else {
                continue;
            };
            let added: Vec<(usize, String)> = users
                .iter()
                .filter_map(|&user| Some((user, self.added_override(user, &target)?)))
                .collect();
            if added.is_empty() || self.is_certain_method(&target) != Some(true) {
                continue;
            }
            let (by, other) = (self.side.name(), self.side.other().name());
            for (user, place) in added {
                let path = self.files.get(user)?.path;
                let known = self.modifiers.get_or_init(|| {
                    let mut found = Vec::new();
                    super::modifiers_java::run(self.all_files, self.opaque, &mut found);
                    found
                });
                if known.iter().any(|f| {
                    f.symbol == name && f.side == Some(self.side) && f.path.as_deref() == path
                }) {
                    continue;
                }
                out.push(Finding {
                    path: path.map(str::to_string),
                    kind: FindingKind::MissingField,
                    symbol: name.to_string(),
                    side: Some(self.side),
                    message: format!(
                        "{by} made `{}.{name}` final, but {other} added an override of it in {place}",
                        target.target.class
                    ),
                });
            }
        }
        Some(())
    }

    /// The method `made`, which `side` has in the file `home`, if only `side`
    /// made it `final` and a class may override it in every version without that.
    fn method_target<'t>(
        &'t self,
        home: usize,
        made: &'t ClassMethod<'a>,
    ) -> Option<MethodTarget<'t, 'a>> {
        let x = self.side.version();
        let method = &made.method;
        let package = self.scan(home, BASE)?.package.as_str();
        let (mut vis, mut public, mut inherits) = (method.vis, true, false);
        for v in 0..4 {
            let scan = self.scan(home, v)?;
            let found = scan.method(made.class, method)?;
            let m = &found.method;
            if scan.package != package
                || m.constant != (v == x || v == MERGED)
                || m.is_static
                || m.vis == Vis::Private
                || (m.returns, m.throws) != (method.returns, method.throws)
                || found.closed
            {
                return None;
            }
            vis = vis.max(m.vis);
            public &= found.class_public && m.vis >= Vis::Protected;
            inherits |= found.inherits;
        }
        Some(MethodTarget {
            target: Target {
                home,
                path: self.files.get(home)?.path.unwrap_or_default(),
                package,
                class: made.class,
                full: format!("{package}.{}", made.class),
                name: method.name,
                public,
                private: false,
            },
            method,
            vis,
            inherits,
        })
    }

    /// Where the merge has the first override of `made` in the file `user`, if
    /// the other side added one there.
    fn added_override(&self, user: usize, made: &MethodTarget) -> Option<String> {
        let y = self.side.other().version();
        let target = &made.target;
        let f = self.files.get(user)?;
        if !mentions(f.src[y], target.class) {
            return None;
        }
        for v in 0..4 {
            // At home, `method_target` found the class to be the only type of
            // its name.
            if user != target.home && self.scan(user, v)?.types.contains(&target.class) {
                return None;
            }
        }
        let old = self.scan(user, BASE)?.may_override(made).len();
        if self.overrides(user, y, made)?.len() <= old {
            return None;
        }
        let merged = self.overrides(user, MERGED, made)?;
        let (sub, method) = merged.first()?;
        let line = f.src[MERGED].get(..method.at)?.matches('\n').count() + 1;
        Some(match sub.label {
            Some(name) => format!("`class {name}` (line {line})"),
            None => format!("`new {}() {{ .. }}` (line {line})", target.class),
        })
    }

    /// The methods in version `v` of the file `user` that surely override
    /// `made` and compile while it is not `final`, in order; `None` if one can't
    /// tell what the class is there.
    fn overrides(
        &self,
        user: usize,
        v: usize,
        made: &MethodTarget,
    ) -> Option<Vec<(&Sub<'a>, &Method<'a>)>> {
        let target = &made.target;
        let (here, there) = (self.scan(user, v)?, self.scan(target.home, v)?);
        let path = self.files.get(user)?.path.unwrap_or_default();
        if !here.knows(path, target) {
            return None;
        }
        let found = here.may_override(made);
        if found.len().saturating_mul(here.heirs.len()) > MAX_LOOKUPS {
            return None;
        }
        let same_scope = user == target.home
            || (here.package == there.package && here.wildcards == there.wildcards);
        let means_same = |sub: &Sub, name: &str| {
            same_scope
                && !made.inherits
                && !sub.implements
                && !here.types.contains(&name)
                && !there.types.contains(&name)
                && here.imports_of(name) == there.imports_of(name)
        };
        let is_sure = |(sub, m): &(&Sub, &Method)| {
            // A class around it may inherit another type of the name.
            let mut around = here.heirs.iter().filter(|h| **h != sub.range);
            m.params.is_some()
                && !m.is_static
                && m.vis >= made.vis
                && m.returns == made.method.returns
                && (m.throws.is_empty() || m.throws == made.method.throws)
                && !around.any(|h| h.contains(&sub.range.start))
                && m.type_names().all(|name| means_same(sub, name))
        };
        Some(found.into_iter().filter(is_sure).collect())
    }

    /// Whether no other class may be meant, and `side` alone compiles: it has
    /// no override of the method. `None` if a file can't be read.
    fn is_certain_method(&self, made: &MethodTarget) -> Option<bool> {
        // A Java file with a syntax error may have such an override.
        let is_java = |text: &str| {
            let mut lines = text.lines().map(str::trim_start);
            lines.any(|line| line.starts_with("package ") && line.contains(';'))
        };
        let class = made.target.class;
        if self.opaque.iter().any(|t| mentions(t, class) || is_java(t))
            || !self.is_declared_once(class)?
        {
            return Some(false);
        }
        let x = self.side.version();
        for (i, f) in self.files.iter().enumerate() {
            if mentions(f.src[x], class)
                && mentions(f.src[x], made.target.name)
                && !self.scan(i, x)?.may_override(made).is_empty()
            {
                return Some(false);
            }
        }
        Some(true)
    }

    /// Whether a file of the merge may declare a type `name`, from the text only.
    fn declares_type(&self, name: &str) -> bool {
        let merged = self.files.iter().map(|f| f.src[MERGED]);
        let mut texts = merged.chain(self.opaque.iter().copied());
        texts.any(|text| may_declare_type(text, name))
    }

    /// Whether no other class may be meant, and `side` alone compiles: it has
    /// no write to the field itself.
    fn is_certain(&self, target: &Target) -> bool {
        // Kotlin can declare it too, and a Java file with a syntax error is here.
        !self.opaque.iter().any(|t| mentions(t, target.class))
            && self.is_sound(target) == Some(true)
    }

    /// Whether the merged Java files declare one type `class`; `None` if a file
    /// that mentions it can't be read.
    fn is_declared_once(&self, class: &str) -> Option<bool> {
        let mut declared = 0;
        for (i, f) in self.files.iter().enumerate() {
            let named = |v: usize| mentions(f.src[v], class);
            if (0..4).any(|v| !f.tree_ok(v) && named(v)) {
                return None;
            }
            if named(MERGED) {
                let types = &self.scan(i, MERGED)?.types;
                declared += types.iter().filter(|t| **t == class).count();
            }
        }
        Some(declared == 1)
    }

    /// [`is_certain`](Self::is_certain) for the Java files; `None` if one can't
    /// be read.
    fn is_sound(&self, target: &Target) -> Option<bool> {
        if !self.is_declared_once(target.class)? {
            return Some(false);
        }
        let x = self.side.version();
        for (i, f) in self.files.iter().enumerate() {
            if mentions(f.src[x], target.class) && mentions(f.src[x], target.name) {
                let writes = self.scan(i, x)?;
                let types = [target.class, &target.full];
                let writes = writes.writes_to(&types, target.name, false)?;
                if !writes.is_empty() {
                    return Some(false);
                }
            }
        }
        let own = self.scan(target.home, x)?.bad_writes(target.name)?;
        Some(own.is_empty())
    }
}

/// The words that may be a name `side` made `final` and `other` added a write
/// of. Reads only the text, so that a merge without such a change costs no
/// parse and no walk.
fn candidates<'a>(base: &'a str, side: &'a str, other: &'a str) -> BTreeSet<&'a str> {
    if other == base {
        return BTreeSet::new();
    }
    let mut names = made_final(base, side);
    if names.is_empty() {
        return names;
    }
    let lines = changed_lines(base, other);
    keep_words_of(&mut names, added_writes(&lines));
    names
}

/// The words that may be a name `side` made `final`, from the text only.
fn made_final<'a>(base: &'a str, side: &'a str) -> BTreeSet<&'a str> {
    let mut names = BTreeSet::new();
    if side == base || !side.contains("final") {
        return names;
    }
    let lines = changed_lines(base, side);
    let added = lines.iter().filter(|(_, n)| **n > 0).map(|(line, _)| *line);
    for line in added.filter(|line| words(line).any(|w| w == "final")) {
        names.extend(words(line));
    }
    let removed = lines.iter().filter(|(_, n)| **n < 0).map(|(line, _)| *line);
    keep_words_of(&mut names, removed);
    names
}

/// Those of `names` that `other` may have added a write `k.name = ..` of, from
/// the text only.
fn wrote_member<'n>(names: &BTreeSet<&'n str>, base: &str, other: &str) -> BTreeSet<&'n str> {
    let mut found = BTreeSet::new();
    if names.is_empty() || other == base {
        return found;
    }
    let lines = changed_lines(base, other);
    for line in added_writes(&lines) {
        let members = words(line).filter_map(|word| names.get(word));
        found.extend(members.filter(|name| {
            // `K.class` and the like are no fields.
            !matches!(**name, "class" | "this" | "super") && may_write_member(line, name)
        }));
    }
    found
}

/// Those of `names` that `other` may have added an override of: a new line has
/// `name(`, or a new `extends` may turn an old method into one. From the text
/// only.
fn wrote_override<'n>(names: &BTreeSet<&'n str>, base: &str, other: &str) -> BTreeSet<&'n str> {
    let mut found = BTreeSet::new();
    if names.is_empty() || other == base {
        return found;
    }
    let lines = changed_lines(base, other);
    for (line, _) in lines.iter().filter(|(_, n)| **n > 0) {
        found.extend(declared_methods(line).filter_map(|word| names.get(word)));
        if words(line).any(|word| word == "extends") {
            found.extend(declared_methods(other).filter_map(|word| names.get(word)));
            // No other line can add a name.
            break;
        }
    }
    found
}

/// The names in `text` right before a `(`, but not those of calls `k.name(`.
fn declared_methods(text: &str) -> impl Iterator<Item = &str> {
    text.match_indices('(').filter_map(|(i, _)| {
        let before = text.get(..i)?.trim_end();
        let is_name = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
        let name = before.get(before.trim_end_matches(is_name).len()..)?;
        let start = before.strip_suffix(name)?.trim_end();
        (!name.is_empty() && !start.ends_with('.')).then_some(name)
    })
}

/// Whether `line` may have `k.name = ..`, `k.name += ..`, `k.name++` or the
/// like, and not just a read such as `m = k.name`.
fn may_write_member(line: &str, name: &str) -> bool {
    let steps = line.contains("++") || line.contains("--");
    line.match_indices(name).any(|(i, _)| {
        let before = line.get(..i).unwrap_or_default();
        let after = line.get(i + name.len()..).unwrap_or_default();
        let after = after.trim_start_matches(|c: char| c == ')' || c.is_whitespace());
        let value = after.trim_start_matches(|c| "+-*/%&|^<>".contains(c));
        let assigns = value.starts_with('=') && !value.starts_with("==");
        before.trim_end().ends_with('.') && (steps || assigns)
    })
}

/// The added lines that may have an assignment.
fn added_writes<'a: 'l, 'l>(
    lines: &'l HashMap<&'a str, isize>,
) -> impl Iterator<Item = &'a str> + 'l {
    let added = lines.iter().filter(|(_, n)| **n > 0).map(|(line, _)| *line);
    added.filter(|line| ["=", "++", "--"].iter().any(|op| line.contains(op)))
}

/// How much more often `side` has each line than `base`, whatever its indent.
fn changed_lines<'a>(base: &'a str, side: &'a str) -> HashMap<&'a str, isize> {
    let mut lines = HashMap::new();
    for (text, step) in [(base, -1), (side, 1)] {
        for line in text.lines() {
            *lines.entry(line.trim()).or_insert(0) += step;
        }
    }
    lines
}

/// Drop the `names` that are in none of `lines`.
fn keep_words_of<'a>(names: &mut BTreeSet<&'a str>, lines: impl Iterator<Item = &'a str>) {
    if !names.is_empty() {
        let found: BTreeSet<&str> = lines.flat_map(words).collect();
        names.retain(|name| found.contains(name));
    }
}

/// The names and keywords in `line`, but no numbers.
fn words(line: &str) -> impl Iterator<Item = &str> {
    line.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .filter(|w| !w.is_empty() && !w.starts_with(|c: char| c.is_ascii_digit()))
}

/// Whether `text` has a keyword that declares a type right before `name`.
fn may_declare_type(text: &str, name: &str) -> bool {
    let mut before = "";
    words(text).any(|word| {
        let keyword = std::mem::replace(&mut before, word);
        let declares = matches!(
            keyword,
            "class" | "interface" | "enum" | "record" | "object" | "typealias"
        );
        declares && word == name
    })
}

/// The `a` of a dotted name `a.b.c`.
fn first_part(name: &str) -> &str {
    name.split('.').next().unwrap_or_default()
}

/// A write as a message shows it: on one line, and cut if it is long.
fn snippet(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(MAX_SNIPPET) {
        Some((end, _)) => format!("{}...", line.get(..end).unwrap_or_default()),
        None => line,
    }
}

/// How a name is bound.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// `final`, with a value from the start.
    Final,
    /// `final`, to be assigned once later.
    BlankFinal,
    Mutable,
    /// A record component, an enum constant, a pattern variable or the like.
    Other,
}

struct Binding<'a> {
    name: &'a str,
    /// The code the name is bound in.
    range: Range<usize>,
    field: bool,
    kind: Kind,
    /// The type of a parameter, local, `for` variable or field, if it is
    /// written as one plain name `K` or a full one `p.K`, or is `var` with a
    /// value `new K(..)`.
    ty: Option<&'a str>,
}

/// How many bindings of a name a version has.
struct Counts {
    constant: usize,
    mutable: usize,
}

/// An assignment to `t` or `this.t`.
struct Write<'a> {
    name: &'a str,
    at: usize,
    /// The whole expression.
    text: &'a str,
    via_this: bool,
    /// The body of the innermost class around it.
    class: Option<Range<usize>>,
    /// It is in a method of that class, not in a constructor or initializer.
    in_method: bool,
    /// Where the innermost lambda or class body around it starts: it can't
    /// assign a local declared before that.
    barrier: usize,
}

/// An assignment to `k.n` or `this.k.n`.
struct FarWrite<'a> {
    /// `k`.
    receiver: &'a str,
    via_this: bool,
    /// `n`.
    name: &'a str,
    at: usize,
    /// The whole expression.
    text: &'a str,
    /// The body of the innermost class around it.
    class: Option<Range<usize>>,
}

/// A field of a top-level class.
struct ClassField<'a> {
    class: &'a str,
    /// The whole declaration of the class.
    range: Range<usize>,
    name: &'a str,
    /// It is `final`.
    constant: bool,
    private: bool,
    /// So is its class.
    public: bool,
}

/// Who can see a declaration, fewest first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Vis {
    Private,
    Package,
    Protected,
    Public,
}

struct Method<'a> {
    name: &'a str,
    /// The type of each parameter as written; `None` if the parameters have a
    /// form not read, or the method has type parameters.
    params: Option<Vec<&'a str>>,
    returns: &'a str,
    /// The whole `throws ..`, or nothing.
    throws: &'a str,
    vis: Vis,
    is_static: bool,
    /// It is `final`.
    constant: bool,
    /// Where its name starts.
    at: usize,
}

impl<'a> Method<'a> {
    /// The names of the types in its signature.
    fn type_names(&self) -> impl Iterator<Item = &'a str> + '_ {
        let params = self.params.iter().flatten().copied();
        let texts = params.chain([self.returns, self.throws]);
        texts.flat_map(words).filter(|word| {
            !matches!(
                *word,
                "boolean"
                    | "byte"
                    | "char"
                    | "double"
                    | "float"
                    | "int"
                    | "long"
                    | "short"
                    | "throws"
                    | "void"
            )
        })
    }
}

/// A method of a top-level class.
struct ClassMethod<'a> {
    class: &'a str,
    class_public: bool,
    /// The class is `final` or `sealed`.
    closed: bool,
    /// The class has a supertype.
    inherits: bool,
    method: Method<'a>,
}

/// A `class B extends K` or `new K() { .. }`.
struct Sub<'a> {
    /// `K`.
    class: &'a str,
    /// `B`; `None` for an anonymous class.
    label: Option<&'a str>,
    /// The whole declaration or expression.
    range: Range<usize>,
    /// It has an `implements`.
    implements: bool,
    methods: Vec<Method<'a>>,
}

/// A single import, `import p.K` or `import static p.K.m`.
struct Import {
    path: String,
    is_static: bool,
}

/// What one version binds and writes.
#[derive(Default)]
struct Scan<'a> {
    bindings: Vec<Binding<'a>>,
    writes: Vec<Write<'a>>,
    far: Vec<FarWrite<'a>>,
    /// The name of every class, interface, enum, record, annotation and type
    /// parameter, wherever declared.
    types: Vec<&'a str>,
    /// Classes with a supertype, which may bring types of any name.
    heirs: Vec<Range<usize>>,
    /// Empty for the default package.
    package: String,
    imports: Vec<Import>,
    /// The `a.b` of each `import a.b.*`, and whether it is static.
    wildcards: BTreeSet<(String, bool)>,
    fields: Vec<ClassField<'a>>,
    methods: Vec<ClassMethod<'a>>,
    subs: Vec<Sub<'a>>,
}

impl<'a> Scan<'a> {
    fn counts(&self, name: &str) -> Counts {
        let count = |kinds: &[Kind]| {
            let same = |b: &&Binding| b.name == name && kinds.contains(&b.kind);
            self.bindings.iter().filter(same).count()
        };
        Counts {
            constant: count(&[Kind::Final, Kind::BlankFinal]),
            mutable: count(&[Kind::Mutable]),
        }
    }

    /// The writes of `name` that surely hit a `final`, in order; `None` if
    /// there is too much to look up.
    fn bad_writes(&self, name: &str) -> Option<Vec<&Write<'a>>> {
        let bindings: Vec<&Binding> = self.bindings.iter().filter(|b| b.name == name).collect();
        let writes: Vec<&Write> = self.writes.iter().filter(|w| w.name == name).collect();
        if bindings.len().saturating_mul(writes.len()) > MAX_LOOKUPS {
            return None;
        }
        let bad = |w: &&Write| {
            let own_field = |b: &Binding| b.field && w.class.as_ref() == Some(&b.range);
            // Scopes nest, so the smallest one around the write is innermost.
            let around = || {
                bindings
                    .iter()
                    .filter(|b| b.range.contains(&w.at) && (!w.via_this || own_field(b)))
            };
            let Some(inner) = around().map(|b| b.range.len()).min() else {
                return false;
            };
            let mut bound = around().filter(|b| b.range.len() == inner);
            let (Some(b), None) = (bound.next(), bound.next()) else {
                return false;
            };
            match b.kind {
                Kind::Final | Kind::BlankFinal if b.field => own_field(b) && w.in_method,
                Kind::Final => w.barrier <= b.range.start,
                _ => false,
            }
        };
        Some(writes.into_iter().filter(bad).collect())
    }

    /// The field `class.name`, if the file has one such class and field.
    fn field(&self, class: &str, name: &str) -> Option<&ClassField<'a>> {
        if self.types.iter().filter(|t| **t == class).count() != 1 {
            return None;
        }
        let same = |f: &&ClassField| f.class == class && f.name == name;
        let mut found = self.fields.iter().filter(same);
        found.next().filter(|_| found.next().is_none())
    }

    /// The method of `class` with the name and parameters of `like`, if the file
    /// has one such class and method.
    fn method(&self, class: &str, like: &Method) -> Option<&ClassMethod<'a>> {
        if like.params.is_none() || self.types.iter().filter(|t| **t == class).count() != 1 {
            return None;
        }
        let same = |m: &&ClassMethod| {
            m.class == class && m.method.name == like.name && m.method.params == like.params
        };
        let mut found = self.methods.iter().filter(same);
        found.next().filter(|_| found.next().is_none())
    }

    /// The methods in subclasses of a `K` that have the name and parameters of
    /// `made`, or parameters that can't be read, in order.
    fn may_override(&self, made: &MethodTarget) -> Vec<(&Sub<'a>, &Method<'a>)> {
        let subs = self.subs.iter().filter(|s| s.class == made.target.class);
        let methods = subs.flat_map(|s| s.methods.iter().map(move |m| (s, m)));
        let same = |(_, m): &(&Sub, &Method)| {
            m.name == made.method.name && (m.params.is_none() || m.params == made.method.params)
        };
        methods.filter(same).collect()
    }

    /// The single imports of `name`, and whether each is static.
    fn imports_of(&self, name: &str) -> BTreeSet<(&str, bool)> {
        let last = |i: &&Import| i.path.rsplit('.').next() == Some(name);
        let named = self.imports.iter().filter(last);
        named.map(|i| (i.path.as_str(), i.is_static)).collect()
    }

    /// Whether the name of `target`'s class surely means it in this file, at
    /// `path`, and the member may be used here. The file declares no other
    /// type of that name.
    fn knows(&self, path: &str, target: &Target) -> bool {
        let near = self.package == target.package;
        if !near && !target.public {
            return false;
        }
        let last = |i: &&Import| i.path.rsplit('.').next() == Some(target.class);
        let mut named = self.imports.iter().filter(last).peekable();
        if named.peek().is_none() {
            // The package's own class wins over any `import q.*`.
            return near && directory(path) == directory(target.path);
        }
        let root = source_root(path, &self.package);
        named.all(|i| !i.is_static && i.path == target.full)
            && root.is_some()
            && root == source_root(target.path, target.package)
    }

    /// Whether the full name `p.K` of `target`'s class surely means it in this
    /// file, at `path`, and the field may be used here. The imports of `K` don't
    /// matter to a full name, but `p` must be nothing else the file names.
    fn knows_full(&self, path: &str, target: &Target) -> bool {
        if target.package.is_empty() || !(target.public || self.package == target.package) {
            return false;
        }
        let first = first_part(target.package);
        let imported = |i: &Import| i.path.rsplit('.').next() == Some(first);
        let root = source_root(path, &self.package);
        root.is_some()
            && root == source_root(target.path, target.package)
            && !self.types.contains(&first)
            && !self.bindings.iter().any(|b| b.name == first)
            && !self.imports.iter().any(imported)
    }

    /// The writes `k.name = ..` and `this.k.name = ..` where `k` is declared as
    /// one of `types`, in order; `None` if there is too much to look up. With
    /// `sure`, only those where no supertype may give `k` or the type another
    /// meaning.
    fn writes_to(&self, types: &[&str], name: &str, sure: bool) -> Option<Vec<&FarWrite<'a>>> {
        let writes: Vec<&FarWrite> = self.far.iter().filter(|w| w.name == name).collect();
        let lookups = self.bindings.len().saturating_add(self.heirs.len());
        if lookups.saturating_mul(writes.len()) > MAX_LOOKUPS {
            return None;
        }
        let hits = |w: &&FarWrite| {
            let around = || {
                let own_field = |b: &Binding| b.field && w.class.as_ref() == Some(&b.range);
                let same = move |b: &&Binding| {
                    b.name == w.receiver && b.range.contains(&w.at) && (!w.via_this || own_field(b))
                };
                self.bindings.iter().filter(same)
            };
            // Scopes nest, so the smallest one around the write is innermost.
            let Some(inner) = around().map(|b| b.range.len()).min() else {
                return false;
            };
            let mut bound = around().filter(|b| b.range.len() == inner);
            let (Some(b), None) = (bound.next(), bound.next()) else {
                return false;
            };
            let certain = || {
                let own = w.class.as_ref().is_some_and(|c| c.start <= b.range.start);
                own && !self.heirs.iter().any(|h| h.contains(&w.at))
            };
            b.ty.is_some_and(|t| types.contains(&t)) && (!sure || certain())
        };
        Some(writes.into_iter().filter(hits).collect())
    }

    /// Bind the name at `node`, if it is one (`_` is not).
    fn bind(&mut self, node: Option<Node>, src: &'a str, range: &Range<usize>, kind: Kind) {
        self.bind_as(node, src, range, kind, false);
    }

    /// Bind the name of `declarator`, whose type `declaration` has.
    fn bind_typed(
        &mut self,
        declaration: Node,
        declarator: Node,
        src: &'a str,
        range: &Range<usize>,
        kind: Kind,
        field: bool,
    ) {
        let before = self.bindings.len();
        let name = declarator.child_by_field_name("name");
        self.bind_as(name, src, range, kind, field);
        let ty = declaration.child_by_field_name("type");
        let ty = ty.filter(|t| {
            matches!(t.kind(), "type_identifier" | "scoped_type_identifier")
                && declarator.child_by_field_name("dimensions").is_none()
        });
        let ty = match ty.and_then(|t| src.get(t.byte_range())) {
            // The `value` of a `for (var k : ks)` is what it loops over.
            Some("var") if declaration.kind() == "local_variable_declaration" => {
                created(declarator, src)
            }
            // Lombok's `val` infers the type, as `var` does.
            // A full name may have type arguments, annotations or comments inside.
            ty => ty.filter(|t| {
                let plain = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '.');
                !matches!(*t, "var" | "val") && t.chars().all(plain)
            }),
        };
        for b in self.bindings.iter_mut().skip(before) {
            b.ty = ty;
        }
    }

    fn bind_as(
        &mut self,
        node: Option<Node>,
        src: &'a str,
        range: &Range<usize>,
        kind: Kind,
        field: bool,
    ) {
        let node = node.filter(|n| n.kind() == "identifier");
        if let Some(name) = node.and_then(|n| src.get(n.byte_range())) {
            self.bindings.push(Binding {
                name,
                range: range.clone(),
                field,
                kind,
                ty: None,
            });
        }
    }

    /// Note the package, the imports and the fields and methods of the top-level
    /// classes.
    fn read_top_level(&mut self, root: Node, src: &'a str) {
        let mut c = root.walk();
        for node in root.named_children(&mut c) {
            match node.kind() {
                "package_declaration" => self.package = dotted(node, src),
                "import_declaration" => {
                    let mut c = node.walk();
                    let parts: Vec<&str> = node.children(&mut c).map(|n| n.kind()).collect();
                    let (path, is_static) = (dotted(node, src), parts.contains(&"static"));
                    if parts.contains(&"asterisk") {
                        self.wildcards.insert((path, is_static));
                    } else {
                        self.imports.push(Import { path, is_static });
                    }
                }
                "class_declaration" => {
                    self.read_fields(node, src);
                    self.read_methods(node, src);
                }
                _ => {}
            }
        }
    }

    /// Note the fields of `class`, unless Lombok may make them `final`.
    fn read_fields(&mut self, class: Node, src: &'a str) {
        let lombok = lombok_may_make_final(class, src);
        let body = class.child_by_field_name("body");
        let (Some(name), Some(body), false) = (node_field(class, "name", src), body, lombok) else {
            return;
        };
        let class_public = has_modifier(class, "public");
        let mut c = body.walk();
        for field in body.named_children(&mut c) {
            if field.kind() != "field_declaration" {
                continue;
            }
            let mut c = field.walk();
            for d in field.children_by_field_name("declarator", &mut c) {
                self.fields
                    .extend(node_field(d, "name", src).map(|n| ClassField {
                        class: name,
                        range: class.byte_range(),
                        name: n,
                        constant: has_modifier(field, "final"),
                        private: has_modifier(field, "private"),
                        public: class_public && has_modifier(field, "public"),
                    }));
            }
        }
    }

    /// Note the methods of `class`, unless Lombok may make the class `final`.
    fn read_methods(&mut self, class: Node, src: &'a str) {
        let lombok = lombok_may_make_final(class, src);
        let body = class.child_by_field_name("body");
        let (Some(name), Some(body), false) = (node_field(class, "name", src), body, lombok) else {
            return;
        };
        let class_public = has_modifier(class, "public");
        let closed = has_modifier(class, "final") || has_modifier(class, "sealed");
        let supertype = |field| class.child_by_field_name(field).is_some();
        let inherits = supertype("superclass") || supertype("interfaces");
        let methods = methods(body, src).into_iter();
        self.methods.extend(methods.map(|method| ClassMethod {
            class: name,
            class_public,
            closed,
            inherits,
            method,
        }));
    }

    /// Bind the parameters of `owner`: a method, constructor, lambda or record.
    fn bind_parameters(&mut self, owner: Node, src: &'a str) {
        let Some(list) = owner.child_by_field_name("parameters") else {
            return;
        };
        let range = owner.byte_range();
        // A lambda's `t -> ..`.
        self.bind(Some(list), src, &range, Kind::Other);
        let mut c = list.walk();
        for p in list.named_children(&mut c) {
            match p.kind() {
                "formal_parameter" => {
                    if owner.kind() == "record_declaration" {
                        self.bind(p.child_by_field_name("name"), src, &range, Kind::Other);
                    } else {
                        self.bind_typed(p, p, src, &range, declared(p), false);
                    }
                }
                "spread_parameter" => {
                    let mut c = p.walk();
                    for d in p.named_children(&mut c) {
                        self.bind(d.child_by_field_name("name"), src, &range, Kind::Other);
                    }
                }
                // A lambda's `(t, u) -> ..`.
                _ => self.bind(Some(p), src, &range, Kind::Other),
            }
        }
    }

    /// Note that the expression `node` writes `target`.
    fn write(&mut self, node: Node, target: Option<Node>, src: &'a str, frames: &Frames) {
        let Some(target) = target.map(unwrapped) else {
            return;
        };
        let (name, via_this) = match target.kind() {
            "identifier" => (src.get(target.byte_range()), false),
            "field_access" => {
                let object = target.child_by_field_name("object");
                if object.map(|o| o.kind()) != Some("this") {
                    self.far.extend(far_write(node, target, src, frames));
                    return;
                }
                (node_field(target, "field", src), true)
            }
            _ => return,
        };
        let (Some(name), Some(text)) = (name, src.get(node.byte_range())) else {
            return;
        };
        self.writes.push(Write {
            name,
            at: target.start_byte(),
            text,
            via_this,
            class: frames.class(),
            in_method: frames.in_method(),
            barrier: frames.barrier(),
        });
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Frame {
    /// The body of a class, interface, enum or annotation.
    Class,
    Method,
    Constructor,
    Lambda,
    Block,
}

impl Frame {
    fn of(kind: &str) -> Option<Self> {
        Some(match kind {
            "class_body" | "enum_body" | "interface_body" | "annotation_type_body" => Frame::Class,
            "method_declaration" => Frame::Method,
            "constructor_declaration" | "compact_constructor_declaration" => Frame::Constructor,
            "lambda_expression" => Frame::Lambda,
            "block"
            | "constructor_body"
            | "switch_block"
            | "switch_rule"
            | "for_statement"
            | "enhanced_for_statement"
            | "try_with_resources_statement"
            | "catch_clause"
            | "record_declaration" => Frame::Block,
            _ => return None,
        })
    }
}

/// The scopes around the node a walk is at.
#[derive(Default)]
struct Frames(Vec<(Range<usize>, Frame)>);

impl Frames {
    fn innermost(&self, want: impl Fn(Frame) -> bool) -> Option<Range<usize>> {
        let found = self.0.iter().rev().find(|(_, frame)| want(*frame));
        found.map(|(range, _)| range.clone())
    }

    fn class(&self) -> Option<Range<usize>> {
        self.innermost(|f| f == Frame::Class)
    }

    /// The method, constructor or lambda around it, else the class body.
    fn callable(&self) -> Option<Range<usize>> {
        self.innermost(|f| f != Frame::Block)
    }

    fn in_method(&self) -> bool {
        let inner = self.0.iter().rev().map(|(_, frame)| *frame);
        inner
            .take_while(|f| *f != Frame::Class)
            .any(|f| f == Frame::Method)
    }

    fn barrier(&self) -> usize {
        self.innermost(|f| matches!(f, Frame::Lambda | Frame::Class))
            .map_or(0, |range| range.start)
    }
}

/// Everything `tree` binds and writes.
fn scan<'a>(tree: &Tree, src: &'a str) -> Scan<'a> {
    let mut out = Scan::default();
    let mut frames = Frames::default();
    walk(tree, |node| {
        if !node.is_named() {
            return;
        }
        let start = node.start_byte();
        while frames.0.last().is_some_and(|(r, _)| r.end <= start) {
            frames.0.pop();
        }
        let frame = Frame::of(node.kind());
        if let Some(frame) = frame {
            frames.0.push((node.byte_range(), frame));
        }
        let name = || node.child_by_field_name("name");
        let mut c = node.walk();
        match node.kind() {
            "method_declaration"
            | "constructor_declaration"
            | "lambda_expression"
            | "record_declaration" => out.bind_parameters(node, src),
            "local_variable_declaration" => {
                let Some(scope) = frames.innermost(|_| true) else {
                    return;
                };
                // Lombok's `val` is final without the word.
                let val = matches!(node_field(node, "type", src), Some("val" | "lombok.val"));
                for d in node.children_by_field_name("declarator", &mut c) {
                    let kind = match declared(node) {
                        _ if val => Kind::Other,
                        Kind::Final if d.child_by_field_name("value").is_none() => Kind::BlankFinal,
                        kind => kind,
                    };
                    let range = d.start_byte()..scope.end;
                    out.bind_typed(node, d, src, &range, kind, false);
                }
            }
            "field_declaration" | "constant_declaration" => {
                let Some(class) = frames.class() else {
                    return;
                };
                let kind = match node.kind() {
                    "field_declaration" => declared(node),
                    _ => Kind::Other,
                };
                for d in node.children_by_field_name("declarator", &mut c) {
                    out.bind_typed(node, d, src, &class, kind, true);
                }
            }
            "enum_constant" => {
                if let Some(class) = frames.class() {
                    out.bind_as(name(), src, &class, Kind::Other, true);
                }
            }
            "enhanced_for_statement" => {
                out.bind_typed(node, node, src, &node.byte_range(), declared(node), false);
            }
            "catch_formal_parameter" | "resource" => {
                if let Some(scope) = frames.innermost(|_| true) {
                    out.bind(name(), src, &scope, Kind::Other);
                }
            }
            "instanceof_expression" => {
                if let Some(scope) = frames.callable() {
                    out.bind(name(), src, &scope, Kind::Other);
                }
            }
            "type_pattern" | "record_pattern_component" => {
                if let Some(scope) = frames.callable() {
                    for n in node.named_children(&mut c) {
                        out.bind(Some(n), src, &scope, Kind::Other);
                    }
                }
            }
            "assignment_expression" => {
                out.write(node, node.child_by_field_name("left"), src, &frames);
            }
            "update_expression" => out.write(node, node.named_child(0), src, &frames),
            _ => {}
        }
        if matches!(
            node.kind(),
            "class_declaration" | "object_creation_expression"
        ) {
            out.subs.extend(subclass(node, src));
        }
        match node.kind() {
            "class_declaration"
            | "interface_declaration"
            | "enum_declaration"
            | "record_declaration"
            | "annotation_type_declaration" => out.types.extend(node_field(node, "name", src)),
            "type_parameter" => {
                let mut children = node.named_children(&mut c);
                let name = children.find(|n| n.kind() == "type_identifier");
                out.types.extend(name.and_then(|n| src.get(n.byte_range())));
            }
            "superclass" | "super_interfaces" | "extends_interfaces" => {
                out.heirs.extend(node.parent().map(|n| n.byte_range()));
            }
            "object_creation_expression"
                if node
                    .named_children(&mut c)
                    .any(|n| n.kind() == "class_body") =>
            {
                out.heirs.push(node.byte_range());
            }
            _ => {}
        }
    });
    out.read_top_level(tree.root_node(), src);
    out
}

/// The class body `node` declares for a subclass `B extends K` or `new K() {}`;
/// `None` for any other class and for a `K` with a dot.
fn subclass<'a>(node: Node, src: &'a str) -> Option<Sub<'a>> {
    let (ty, body, label) = if node.kind() == "class_declaration" {
        let superclass = node.child_by_field_name("superclass")?;
        let mut c = superclass.walk();
        let ty = superclass.named_children(&mut c).find(|n| !n.is_extra())?;
        let name = node_field(node, "name", src)?;
        (ty, node.child_by_field_name("body")?, Some(name))
    } else {
        // Not `outer.new K() {}`, which names a member of `outer`'s type.
        if node.child(0)?.kind() != "new" {
            return None;
        }
        let mut c = node.walk();
        let body = node
            .named_children(&mut c)
            .find(|n| n.kind() == "class_body")?;
        (node.child_by_field_name("type")?, body, None)
    };
    let ty = match ty.kind() {
        "generic_type" => ty.named_child(0)?,
        _ => ty,
    };
    if ty.kind() != "type_identifier" {
        return None;
    }
    Some(Sub {
        class: src.get(ty.byte_range())?,
        label,
        range: node.byte_range(),
        implements: node.child_by_field_name("interfaces").is_some(),
        methods: methods(body, src),
    })
}

/// The methods declared right in the class body `body`.
fn methods<'a>(body: Node, src: &'a str) -> Vec<Method<'a>> {
    let mut c = body.walk();
    let members = body.named_children(&mut c);
    let methods = members.filter(|n| n.kind() == "method_declaration");
    methods.filter_map(|n| method(n, src)).collect()
}

fn method<'a>(node: Node, src: &'a str) -> Option<Method<'a>> {
    let name = node.child_by_field_name("name")?;
    let mut c = node.walk();
    let throws = node.children(&mut c).find(|n| n.kind() == "throws");
    let readable = ["type_parameters", "dimensions"]
        .iter()
        .all(|field| node.child_by_field_name(field).is_none());
    Some(Method {
        name: src.get(name.byte_range())?,
        params: readable.then(|| parameter_types(node, src)).flatten(),
        returns: node_field(node, "type", src)?,
        throws: throws.map_or(Some(""), |n| src.get(n.byte_range()))?,
        vis: match () {
            () if has_modifier(node, "public") => Vis::Public,
            () if has_modifier(node, "protected") => Vis::Protected,
            () if has_modifier(node, "private") => Vis::Private,
            () => Vis::Package,
        },
        is_static: has_modifier(node, "static"),
        constant: has_modifier(node, "final"),
        at: name.start_byte(),
    })
}

/// The types of the parameters of `method`, if each is a primitive, one plain
/// name or an array of those.
fn parameter_types<'a>(method: Node, src: &'a str) -> Option<Vec<&'a str>> {
    let list = method.child_by_field_name("parameters")?;
    let mut c = list.walk();
    let mut types = Vec::new();
    for p in list.named_children(&mut c) {
        if p.is_extra() || p.kind() == "receiver_parameter" {
            continue;
        }
        if p.kind() != "formal_parameter" || p.child_by_field_name("dimensions").is_some() {
            return None;
        }
        let ty = node_field(p, "type", src)?;
        let plain = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '[' | ']');
        if !ty.chars().all(plain) {
            return None;
        }
        types.push(ty);
    }
    Some(types)
}

/// The class `K` of a `declarator` whose value is `new K(..)`; `None` for an
/// anonymous class, `o.new K()` and any other type or value.
fn created<'a>(declarator: Node, src: &'a str) -> Option<&'a str> {
    let value = declarator.child_by_field_name("value")?;
    if value.kind() != "object_creation_expression" || value.child(0)?.kind() != "new" {
        return None;
    }
    let mut c = value.walk();
    if value.children(&mut c).any(|n| n.kind() == "class_body") {
        return None;
    }
    let ty = value.child_by_field_name("type")?;
    let plain = ty.kind() == "type_identifier";
    plain.then(|| src.get(ty.byte_range()))?
}

/// The assignment `node` to `target`, if that is `k.n` or `this.k.n`.
fn far_write<'a>(node: Node, target: Node, src: &'a str, frames: &Frames) -> Option<FarWrite<'a>> {
    // `K.super.n`.
    let above = |access: Node| {
        let mut c = access.walk();
        let found = access.children(&mut c).any(|n| n.kind() == "super");
        found
    };
    let object = target.child_by_field_name("object")?;
    if above(target) {
        return None;
    }
    let (receiver, via_this) = match object.kind() {
        "identifier" => (src.get(object.byte_range())?, false),
        "field_access"
            if !above(object) && object.child_by_field_name("object")?.kind() == "this" =>
        {
            (node_field(object, "field", src)?, true)
        }
        _ => return None,
    };
    Some(FarWrite {
        receiver,
        via_this,
        name: node_field(target, "field", src)?,
        at: target.start_byte(),
        text: src.get(node.byte_range())?,
        class: frames.class(),
    })
}

/// The directory of the file at `path`.
fn directory(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// The directory of the file at `path` without those of its package; `None` if
/// it doesn't end in them.
fn source_root<'p>(path: &'p str, package: &str) -> Option<&'p str> {
    let dir = directory(path);
    if package.is_empty() {
        return Some(dir);
    }
    match dir.strip_suffix(package.replace('.', "/").as_str())? {
        "" => Some(""),
        // `ap` does not end in the directory `p`.
        root => root.strip_suffix('/'),
    }
}

/// The dotted name in a package or import declaration, without the comments
/// and spaces that may be in it.
fn dotted(declaration: Node, src: &str) -> String {
    let is_name = |n: &Node| matches!(n.kind(), "identifier" | "scoped_identifier");
    let mut c = declaration.walk();
    let mut node = declaration.named_children(&mut c).find(is_name);
    let mut parts = Vec::new();
    while let Some(n) = node {
        let last = n.child_by_field_name("name").unwrap_or(n);
        parts.push(src.get(last.byte_range()).unwrap_or_default());
        node = n.child_by_field_name("scope");
    }
    parts.reverse();
    parts.join(".")
}

/// Whether the declaration `node` has the modifier `word`.
fn has_modifier(node: Node, word: &str) -> bool {
    modifiers(node).iter().any(|m| m.kind() == word)
}

/// Whether `class` has a Lombok annotation that may make it or its fields
/// `final`.
fn lombok_may_make_final(class: Node, src: &str) -> bool {
    modifiers(class).into_iter().any(|m| {
        let name = node_field(m, "name", src).and_then(|n| n.rsplit('.').next());
        matches!(name.map(str::trim), Some("Value" | "FieldDefaults"))
    })
}

/// The modifiers and annotations of the declaration `node`.
fn modifiers(node: Node) -> Vec<Node> {
    let mut c = node.walk();
    let Some(list) = node.children(&mut c).find(|n| n.kind() == "modifiers") else {
        return Vec::new();
    };
    let mut c = list.walk();
    let all = list.children(&mut c).collect();
    all
}

/// Whether the declaration `node` has the modifier `final`. An annotation in
/// its modifiers may contain the word, so the text is not searched.
fn declared(node: Node) -> Kind {
    if has_modifier(node, "final") {
        Kind::Final
    } else {
        Kind::Mutable
    }
}

#[cfg(test)]
mod tests {
    use super::{
        candidates, made_final, may_declare_type, run, snippet, source_root, wrote_member,
        wrote_override,
    };
    use crate::checks::{analyze_file, FileVersions};

    /// Without such a change nothing is parsed or walked.
    #[test]
    fn only_a_new_final_and_a_new_write_of_one_name_pass_the_text_gate() {
        let base = "int t = n;\nf();\n";
        let made = "final int t = n;\nf();\n";
        let wrote = "int t = n;\nf();\nt += 1;\n";
        for (base, side, other, want) in [
            (base, made, wrote, &["t"][..]),
            (base, made, "int t = n;\nf();\nt++;\n", &["t"]),
            (base, made, "int t = n;\nf();\n--t;\n", &["t"]),
            (
                "int é = n;\n",
                "final int é = n;\n",
                "int é = n;\né = 1;\n",
                &["é"],
            ),
            // Neither side, or only one, changed anything.
            (base, base, wrote, &[]),
            (base, made, base, &[]),
            // No `final`.
            (base, "int t = 2;\nf();\n", wrote, &[]),
            // A brand-new declaration.
            (base, "int t = n;\nf();\nfinal int t = 3;\n", wrote, &[]),
            // A new indent.
            (
                "final int t = n;\n",
                "  final int t = n;\n",
                "final int t = n;\nt = 1;\n",
                &[],
            ),
            // `final` removed.
            (made, base, "final int t = n;\nf();\nt = 1;\n", &[]),
            // Not the word.
            (base, "int t = finalize();\nf();\n", wrote, &[]),
            (base, "int t = éfinal;\nf();\n", wrote, &[]),
            // No write, or of another name or a number.
            (base, made, "int t = n;\nf();\ng(t);\n", &[]),
            (base, made, "int t = n;\nf();\ntt = 1;\n", &[]),
            (
                "int t = 1;\n",
                "final int t = 1;\n",
                "int t = 1;\nu = 1;\n",
                &[],
            ),
        ] {
            let found: Vec<&str> = candidates(base, side, other).into_iter().collect();
            assert_eq!(found, want, "{base:?} -> {side:?} and {other:?}");
        }
    }

    /// Without a hit in both texts, no tree of either file is touched.
    #[test]
    fn only_a_new_final_and_a_new_member_write_pass_the_text_gate() {
        let base = "int n = 1;\n";
        let made = "final int n = 1;\n";
        let user = "k.n = 1;\n";
        for (side, other, want) in [
            (made, "k.n = 1;\nk.n = 2;\n", &["n"][..]),
            (made, "k.n = 1;\nk.n++;\n", &["n"]),
            (made, "k.n = 1;\n--k.n;\n", &["n"]),
            (made, "k.n = 1;\nk . n >>>= 2;\n", &["n"]),
            // Neither side, or only one, changed anything.
            (base, "k.n = 1;\nk.n = 2;\n", &[]),
            (made, user, &[]),
            // Not `final`.
            ("int n = 2;\n", "k.n = 1;\nk.n = 2;\n", &[]),
            // A new indent, a read, another name, and no member.
            (made, "  k.n = 1;\n", &[]),
            (made, "k.n = 1;\nf(k.n);\n", &[]),
            (made, "k.n = 1;\nm = k.n;\n", &[]),
            (made, "k.n = 1;\nif (k.n == 2) m = 1;\n", &[]),
            (made, "k.n = 1;\nk.nn = 2;\n", &[]),
            (made, "k.n = 1;\nn = 2;\n", &[]),
        ] {
            let names = made_final(base, side);
            let found: Vec<&str> = wrote_member(&names, user, other).into_iter().collect();
            assert_eq!(found, want, "{side:?} and {other:?}");
        }
        let words = made_final("Class<?> class;\n", "final Class<?> class;\n");
        assert!(wrote_member(&words, "", "c = K.class;\n").is_empty());
    }

    #[test]
    fn only_a_new_final_and_a_new_method_or_extends_pass_the_text_gate() {
        let base = "class K { void m() { } }\n";
        let made = "class K { final void m() { } }\n";
        let user = "class U {\n  void m() { }\n}\n";
        for (side, other, want) in [
            (
                made,
                "class U {\n  void m() { }\n  void m() { a(); }\n}\n",
                &["m"][..],
            ),
            (
                made,
                "class U {\n  void m() { }\n  K k = new K() { void m () { } };\n}\n",
                &["K", "m"],
            ),
            (made, "class U extends K {\n  void m() { }\n}\n", &["m"]),
            // Neither side, or only one, changed anything.
            (base, "class U extends K {\n  void m() { }\n}\n", &[]),
            (made, user, &[]),
            // Not `final`, a new indent, a call, another name, no `(`.
            (
                "class K { public void m() { } }\n",
                "void m() { a(); }\n",
                &[],
            ),
            (made, "class U {\n    void m() { }\n}\n", &[]),
            (
                made,
                "class U {\n  void m() { }\n  { k.m(); k . m (); }\n}\n",
                &[],
            ),
            (made, "class U {\n  void m() { }\n  void mm() { }\n}\n", &[]),
            (made, "class U {\n  void m() { }\n  int m = 1;\n}\n", &[]),
            // `extends` without such a method.
            (made, "class U extends K {\n}\n", &[]),
        ] {
            let names = made_final(base, side);
            let found: Vec<&str> = wrote_override(&names, user, other).into_iter().collect();
            assert_eq!(found, want, "{side:?} and {other:?}");
        }
    }

    #[test]
    fn an_override_parses_nothing_without_both_changes() {
        let base = "class K { void m() { } }\n";
        let made = "class K { final void m() { } }\n";
        let user = "class U {\n}\n";
        let wrote = "class U {\n  K k() { return new K() { void m() { } }; }\n}\n";
        let call = "class U {\n  void f(K k) { k.m(); }\n}\n";
        for (what, made, wrote, want) in [
            ("no final", "class K { public void m() { } }\n", wrote, 0),
            ("no override", made, user, 0),
            ("only a call", made, call, 0),
            ("both", made, wrote, 1),
        ] {
            let found = count(&[
                file("K.java", [base, made, base, made]),
                file("U.java", [user, user, wrote, wrote]),
            ]);
            assert_eq!(found.0, want, "{what}");
            assert_eq!(found.1 > 0, want > 0, "{what}: {} parses", found.1);
        }
    }

    fn file<'a>(path: &'a str, [base, ours, theirs, merged]: [&'a str; 4]) -> FileVersions<'a> {
        FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        }
    }

    /// The findings and parses for `p/K.java` changed to `made` by one side and
    /// `p/U.java` changed to `wrote` by the other.
    fn check(made: &str, wrote: &str) -> (usize, usize) {
        count(&[
            file("p/K.java", [K, made, K, made]),
            file("p/U.java", [U, U, wrote, wrote]),
        ])
    }

    /// The findings and parses for `files`.
    fn count(files: &[FileVersions]) -> (usize, usize) {
        // Without kept trees, every tree the check asks for is a parse.
        let files: Vec<_> = files
            .iter()
            .map(|f| analyze_file(f, false).expect("parses"))
            .collect();
        let parses = || crate::parse::CACHED_PARSES.with(|n| n.get());
        let before = parses();
        let mut out = Vec::new();
        run(&files, &[], &mut out);
        (out.len(), parses() - before)
    }

    const K: &str = "package p;\nclass K {\n  int n = 1;\n}\n";
    const U: &str = "package p;\nclass U {\n}\n";

    #[test]
    fn it_parses_nothing_without_both_changes() {
        let made = K.replace("int n", "final int n");
        let wrote = U.replace("{\n", "{\n  void f(K k) { k.n = 2; }\n");
        let read = U.replace("{\n", "{\n  int m = new K().n;\n");
        for (what, made, wrote) in [
            ("no final", K.replace("int n", "long n"), &wrote),
            ("no write", made.clone(), &U.to_string()),
            ("only a read", made.clone(), &read),
        ] {
            assert_eq!(check(&made, wrote), (0, 0), "{what}");
        }
        // Two texts of each file, however often they are asked for.
        assert_eq!(check(&made, &wrote), (1, 4));

        // The same for the full name of the class.
        let full = wrote.replace("K k", "p.K k");
        assert_eq!(check(&K.replace("int n", "long n"), &full), (0, 0));
        assert_eq!(check(&made, &full), (1, 4));
    }

    #[test]
    fn a_type_declaration_is_found_in_the_text() {
        for (text, want) in [
            ("package q;\nclass p {\n}\n", true),
            ("public interface p<T> { }", true),
            ("typealias p = q.L", true),
            ("package p;\nclass K {\n}\n", false),
            ("class pp { p.K k; }", false),
            ("", false),
        ] {
            assert_eq!(may_declare_type(text, "p"), want, "{text:?}");
        }
    }

    #[test]
    fn one_file_is_parsed_only_with_both_changes_and_once_a_version() {
        let own = |field: &str, body: &str| {
            format!("class K {{\n  {field} n = 1;\n  void a() {{ }}\n  void f(K o) {{\n    {body}\n  }}\n}}\n")
        };
        let base = own("int", "");
        let made = own("final int", "");
        for (body, want) in [
            ("o.n = 2;", (1, 4)),
            // Both rules look at the file.
            ("o.n = 2; n = 2;", (1, 4)),
            ("g(o.n);", (0, 0)),
        ] {
            let (wrote, merged) = (own("int", body), own("final int", body));
            let texts = [&*base, &*made, &*wrote, &*merged];
            assert_eq!(count(&[file("K.java", texts)]), want, "{body}");
            let only_write = [&*base, &*base, &*wrote, &*wrote];
            assert_eq!(count(&[file("K.java", only_write)]), (0, 0), "{body}");
        }
        let only_final = [&*base, &*made, &*base, &*made];
        assert_eq!(count(&[file("K.java", only_final)]), (0, 0));
    }

    #[test]
    fn a_source_root_is_the_directory_above_the_package() {
        for (path, package, want) in [
            ("p/K.java", "p", Some("")),
            ("src/p/q/K.java", "p.q", Some("src")),
            ("src/K.java", "", Some("src")),
            ("K.java", "", Some("")),
            ("ap/K.java", "p", None),
            ("src/K.java", "p", None),
        ] {
            assert_eq!(source_root(path, package), want, "{path} in {package:?}");
        }
    }

    #[test]
    fn a_snippet_is_one_short_line() {
        assert_eq!(snippet("a  =\n\tb"), "a = b");
        assert_eq!(snippet(&"é".repeat(60)), "é".repeat(60));
        assert_eq!(snippet(&"é".repeat(61)), format!("{}...", "é".repeat(60)));
    }
}
