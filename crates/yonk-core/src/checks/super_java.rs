//! Part of check 4, [`FindingKind::ArityMismatch`]: one side changes how many
//! arguments the constructors of a Java class take, or a method of it, the other
//! adds a subclass, with a name or anonymous, that calls the old one by
//! `super(..)` or `super.run(..)`. Git merges this cleanly, but the result does
//! not compile (`constructor A in class A cannot be applied to given types`).
//!
//! # What counts
//!
//! A class is followed when every version of the merge declares it once, in the
//! same file and at the same type path, and one side alone changed the numbers
//! of parameters its constructors have, which the merge kept. A class that
//! writes no constructor has one without parameters. The calls are those of the
//! classes that name it in `extends`, and of its anonymous subclasses:
//!
//! - an explicit `super(..)` or `o.super(..)`;
//! - the implicit `super()` of a constructor that starts with neither `super(..)`
//!   nor `this(..)`, and of a class that writes no constructor;
//! - `new A(..) {}`, whose arguments go to the constructor of `A`.
//!
//! A call is reported when the other side added it, a constructor that side had
//! and the subclass may use took that many arguments, and none of the merged
//! class does. If any version before the merge has a call that its own
//! constructors don't take, the class is left alone: it was broken before the
//! merge, or is misread here.
//!
//! A method `run` is followed by the same rules when every version of the class
//! declares it once, neither `static` nor `abstract` and without varargs. Its
//! calls are the `super.run(..)` in the bodies of those subclasses, lambdas
//! included.
//!
//! `arity.rs` never looks at the implicit calls, so all of them are reported
//! here. It does report the explicit ones and `new A(..) {}` in the file of the
//! base class and in a file with a `package`, so here only those in another file
//! without a `package` are. It never reports `super.run(..)`, so all of those
//! are reported here.
//!
//! # What is left out
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out: a merge with a Java file that can't be parsed (see [`looks_like_java`]);
//! a base class or subclass for which Lombok may generate a constructor (of
//! such a subclass, only the implicit calls); a base class whose name is
//! declared twice, is a type parameter, or is imported from elsewhere; one of
//! another source tree (see [`sees`]); and a subclass inside a type with a
//! supertype the merge doesn't show, from which it may inherit another type of
//! that name. For a base class in the default package, also a merge with any
//! file that can't be parsed and has its name: such a Java file has no
//! `package` to know it by.
//!
//! A method may have an overload that takes the call, so it is also left out
//! when a supertype of the base class declares one of that name, even the one it
//! overrides, or is not shown by the merge; when Lombok may write methods for
//! the base class or such a supertype; and when `Object` has one of that name.
//!
//! Known misses: `extends p.A`, `extends Outer.A` and `extends @N A`; a base
//! class imported with `.*`; `new p.A(..) {}`, `o.new A(..) {}` and
//! `new @N A(..) {}`; an anonymous subclass in a file whose methods are outside
//! any class; a constructor whose parameter types change while their number
//! stays, or that only becomes less visible; and the calls that are `arity.rs`'s
//! to report but that it leaves out. Of methods: a call through a class in
//! between (`U extends M`, `M extends K`), `U.super.run(..)`, `super::run`, a
//! file whose only such calls are written `super.<T>run(..)`, a `static`,
//! overloaded or varargs method, and a change of parameter types only.
//!
//! # Cost
//!
//! A search for the words `extends` and `new` in the Java files one side changed,
//! and for the names after them, followed by `(`, in those the other side
//! changed; for methods, a search for `super.run(` and for the declarations of
//! `run` in the same files. Only when the parameters there differ from base: one
//! walk of that file's versions. Only when the number of them changed: one walk of
//! every merged Java file, and then, only if one has a call that no longer fits,
//! of the other versions. No version is walked twice, nor one that equals another.

use super::paths_rust::{children, text};
use super::{
    mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, RepoFiles, BASE, MERGED, OURS,
    THEIRS,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use tree_sitter::{Node, Tree};

// The helpers under "One file", "Syntax" and "All files" have twins in
// `record_java.rs`, and `LOMBOK_CONSTRUCTORS` one in `visibility_java.rs`, which
// are private there.

/// Lombok annotations that generate constructors.
const LOMBOK_CONSTRUCTORS: &[&str] = &[
    "Data",
    "Value",
    "Builder",
    "SuperBuilder",
    "AllArgsConstructor",
    "RequiredArgsConstructor",
    "NoArgsConstructor",
    "StandardException",
];

/// Lombok annotations, on a type or a member, that generate methods.
const LOMBOK_METHODS: &[&str] = &[
    "Data",
    "Value",
    "Getter",
    "Setter",
    "With",
    "Wither",
    "Builder",
    "SuperBuilder",
    "Delegate",
    "Tolerate",
];

/// Methods every class has.
const OBJECT_METHODS: &[&str] = &[
    "equals",
    "hashCode",
    "toString",
    "getClass",
    "notify",
    "notifyAll",
    "wait",
    "clone",
    "finalize",
];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    _repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let files: Vec<&FileAnalysis> = files.iter().filter(|f| f.lang.name() == "java").collect();
    let changed = |v: usize| files.iter().any(|f| f.src[v] != f.src[BASE]);
    if !changed(OURS) || !changed(THEIRS) {
        return;
    }
    let candidates = candidates(&files);
    if candidates.is_empty() || opaque.iter().any(|text| looks_like_java(text)) {
        return;
    }
    // `None`: a version can't be read, so its calls are unknown.
    if let Some(found) = findings(&files, &candidates, opaque) {
        out.extend(found);
    }
}

fn findings(
    files: &[&FileAnalysis],
    candidates: &[Candidate],
    opaque: &[&str],
) -> Option<Vec<Finding>> {
    let mut reader = Reader::new(files);
    let mut targets = Vec::new();
    for candidate in candidates {
        targets.extend(recounted(&mut reader, candidate)?);
    }
    // Java without a `package`, which `looks_like_java` can't tell.
    targets.retain(|t| !t.default_package || !opaque.iter().any(|text| mentions(text, &t.name)));
    if targets.is_empty() {
        return Some(Vec::new());
    }
    let merged = Version::new(&mut reader, MERGED)?;
    let mut broken: Vec<(&Target, Vec<Site>)> =
        targets.iter().map(|t| (t, merged.calls(t))).collect();
    for (t, sites) in &mut broken {
        sites.retain(|s| !accepts(&t.new, s.call.arguments()));
    }
    broken.retain(|(t, sites)| !sites.is_empty() && merged.is_sole(t).is_some());
    if broken.is_empty() {
        return Some(Vec::new());
    }
    let base = Version::new(&mut reader, BASE)?;
    let ours = Version::new(&mut reader, OURS)?;
    let theirs = Version::new(&mut reader, THEIRS)?;

    let mut out = Vec::new();
    for (t, sites) in broken {
        let (side, other) = match t.side {
            MergeSide::Ours => (&ours, &theirs),
            MergeSide::Theirs => (&theirs, &ours),
        };
        let (before, mut after) = (base.calls(t), other.calls(t));
        let misfit =
            |sites: &[Site], c: &Counts| sites.iter().any(|s| !accepts(c, s.call.arguments()));
        if misfit(&side.calls(t), &t.new) || misfit(&before, &t.old) || misfit(&after, &t.old) {
            continue; // Broken before the merge.
        }
        after.retain(|s| other.reaches(t, s).is_some());
        let mut by_file: BTreeMap<(usize, Form), Vec<Site>> = BTreeMap::new();
        for s in sites {
            let count = |sites: &[Site]| sites.iter().filter(|o| o.is_like(&s)).count();
            let form = s.call.form();
            // `arity.rs` reports those.
            let is_owned = matches!(form, Form::Explicit | Form::Anonymous)
                && (s.file == t.file || merged.files.get(s.file)?.package.is_some());
            if count(&after) > count(&before) && !is_owned {
                by_file.entry((s.file, form)).or_default().push(s);
            }
        }
        for ((file, form), sites) in by_file {
            let f = files.get(file)?;
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::ArityMismatch,
                symbol: t.method.as_ref().unwrap_or(&t.name).clone(),
                side: Some(t.side),
                message: t.message(form, &sites, f.src[MERGED])?,
            });
        }
    }
    Some(out)
}

/// Whether `text`, of a file that has no path here because it was not
/// analyzed, is Java: it has a `package a.b;`, which Go and Kotlin write
/// without the `;`, and is no protobuf file, which starts with `syntax = ..;`.
fn looks_like_java(text: &str) -> bool {
    let mut package = false;
    for line in text.lines().map(str::trim_start) {
        if line.starts_with("syntax") {
            return false;
        }
        package |= line
            .strip_prefix("package ")
            .is_some_and(|rest| rest.contains(';'));
    }
    package
}
// ------------------------------------------------------------------- Gate

/// A class whose constructors, or a method of it, one side may have changed.
struct Candidate<'a> {
    file: usize,
    /// Its simple name.
    class: &'a str,
    /// `None` for its constructors.
    method: Option<&'a str>,
    side: MergeSide,
}

/// The classes changed in `file` by `side` that a file the other side changed
/// extends or creates; for a method, one that also has a `super.run(`. Only
/// from the text, so it may name too many.
fn candidates<'a>(files: &[&FileAnalysis<'a>]) -> Vec<Candidate<'a>> {
    let mut out = Vec::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (x, y) = (side.version(), side.other().version());
        let mut names: BTreeSet<&'a str> = BTreeSet::new();
        let mut methods: BTreeSet<(&'a str, &'a str)> = BTreeSet::new();
        for f in files.iter().filter(|f| f.src[y] != f.src[BASE]) {
            let classes: BTreeSet<&'a str> = extended(f.src[y]).chain(created(f.src[y])).collect();
            if !classes.is_empty() {
                for method in super_methods(f.src[y]) {
                    methods.extend(classes.iter().map(|&class| (class, method)));
                }
            }
            names.extend(classes);
        }
        for (file, f) in files.iter().enumerate() {
            let (base, changed) = (f.src[BASE], f.src[x]);
            if changed == base {
                continue;
            }
            let mut add = |class, method| {
                out.push(Candidate {
                    file,
                    class,
                    method,
                    side,
                });
            };
            for &name in names.iter().filter(|&&name| f.simple[BASE].contains(name)) {
                if heads(base, name) != heads(changed, name) {
                    add(name, None);
                }
            }
            for &(class, method) in &methods {
                if !f.simple[BASE].contains(class) {
                    continue;
                }
                let old = declared_heads(base, method);
                if !old.is_empty() && old != declared_heads(changed, method) {
                    add(class, Some(method));
                }
            }
        }
    }
    out
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// What is before and after each whole word `word` of `text`.
fn around<'a>(text: &'a str, word: &str) -> Vec<(&'a str, &'a str)> {
    text.match_indices(word)
        .filter_map(|(i, found)| Some((text.get(..i)?, text.get(i + found.len()..)?)))
        .filter(|(before, after)| !before.ends_with(is_word) && !after.starts_with(is_word))
        .collect()
}

/// The word after each `extends`.
fn extended(src: &str) -> impl Iterator<Item = &str> {
    words_after(src, "extends")
}

/// The word after each `new`: a class, of which this may be a subclass, or
/// anything else.
fn created(src: &str) -> impl Iterator<Item = &str> {
    words_after(src, "new")
}

/// The word after each whole word `word`.
fn words_after<'a>(src: &'a str, word: &str) -> impl Iterator<Item = &'a str> {
    around(src, word)
        .into_iter()
        .filter_map(|(_, after)| after.trim_start().split(|c| !is_word(c)).next())
        .filter(|name| !name.is_empty())
}

/// The `run` of each `super.run(`, but for the methods of `Object`.
fn super_methods(src: &str) -> BTreeSet<&str> {
    around(src, "super")
        .into_iter()
        .filter_map(|(_, after)| {
            let after = after.trim_start().strip_prefix('.')?.trim_start();
            let (name, rest) = after.split_at(after.find(|c| !is_word(c))?);
            (!name.is_empty() && rest.trim_start().starts_with('(')).then_some(name)
        })
        .filter(|name| !OBJECT_METHODS.contains(name))
        .collect()
}

/// The `(..)` after each `name` that no `new` is before, sorted: those of its
/// constructors, and maybe others.
fn heads<'a>(src: &'a str, name: &str) -> Vec<&'a str> {
    heads_after(src, name, |before| last_word(before) != "new")
}

/// The `(..)` after each `name` that a type is before, sorted: those of the
/// methods declared by that name, and rarely others (`a > run(1)`).
fn declared_heads<'a>(src: &'a str, name: &str) -> Vec<&'a str> {
    heads_after(src, name, |before| match before.chars().next_back() {
        Some(']') => true,
        Some('>') => !before.ends_with("->"),
        Some(c) if is_word(c) => !matches!(
            last_word(before),
            "new" | "return" | "else" | "do" | "yield" | "assert" | "throw"
        ),
        _ => false,
    })
}

/// The word `text` ends in, or nothing.
fn last_word(text: &str) -> &str {
    text.rsplit(|c| !is_word(c)).next().unwrap_or_default()
}

/// The `(..)` after each `name` for which `keep` takes the text before it,
/// sorted.
fn heads_after<'a>(src: &'a str, name: &str, keep: impl Fn(&str) -> bool) -> Vec<&'a str> {
    let mut out: Vec<&str> = around(src, name)
        .into_iter()
        .filter(|(before, _)| keep(before.trim_end()))
        .map(|(_, after)| after.trim_start())
        .filter(|after| after.starts_with('('))
        .map(|after| {
            let mut depth = 0usize;
            let end = after.find(|c| {
                match c {
                    '(' => depth += 1,
                    ')' => depth = depth.saturating_sub(1),
                    _ => {}
                }
                depth == 0
            });
            end.and_then(|end| after.get(..end)).unwrap_or(after)
        })
        .collect();
    out.sort_unstable();
    out
}

// ---------------------------------------------------------------- Targets

/// The parameters of each constructor of a class, or of its one method: how many
/// before a varargs one, and whether it has one.
type Counts = BTreeSet<(usize, bool)>;

fn accepts(counts: &Counts, n: usize) -> bool {
    counts.iter().any(|&c| takes(c, n))
}

fn takes((fixed, varargs): (usize, bool), n: usize) -> bool {
    n == fixed || (varargs && n > fixed)
}

/// `1 argument`, `1 or 3 arguments`, `0 or at least 2 arguments`.
fn describe(counts: &Counts) -> String {
    let from = counts.iter().filter(|c| c.1).map(|c| c.0).min();
    let mut parts: Vec<String> = counts
        .iter()
        .filter(|c| !c.1 && from.map_or(true, |from| c.0 < from))
        .map(|c| c.0.to_string())
        .collect();
    parts.extend(from.map(|from| format!("at least {from}")));
    let last = parts.pop().unwrap_or_default();
    if parts.is_empty() {
        let s = if last.rsplit(' ').next() == Some("1") {
            ""
        } else {
            "s"
        };
        return format!("{last} argument{s}");
    }
    format!("{} or {last} arguments", parts.join(", "))
}

/// A class whose constructors, or a method of it, one side changed.
struct Target {
    file: usize,
    /// `Outer.A`
    path: String,
    /// `A`
    name: String,
    /// `None` for its constructors.
    method: Option<String>,
    side: MergeSide,
    old: Counts,
    new: Counts,
    /// Whether some version of the file has no `package`.
    default_package: bool,
}

impl Target {
    /// `None` if a call is not in `src`, the merged text of their file.
    fn message(&self, form: Form, sites: &[Site], src: &str) -> Option<String> {
        let mut by_type: BTreeMap<&str, BTreeSet<usize>> = BTreeMap::new();
        for s in sites {
            let line = src.get(..s.at)?.matches('\n').count() + 1;
            by_type.entry(&s.path).or_default().insert(line);
        }
        let places: Vec<String> = by_type
            .iter()
            .map(|(ty, lines)| {
                let s = if lines.len() == 1 { "" } else { "s" };
                let lines: Vec<String> = lines.iter().map(usize::to_string).collect();
                // The path of an anonymous class ends in its empty name.
                let ty = ty.trim_end_matches('.');
                format!("`{ty}` (line{s} {})", lines.join(", "))
            })
            .collect();
        let (side, other) = (self.side.name(), self.side.other().name());
        let name = &self.name;
        let changed = || {
            format!(
                "changed the constructors of `{name}` to take {}",
                describe(&self.new)
            )
        };
        let passed = || describe(&sites.iter().map(|s| (s.call.arguments(), false)).collect());
        let es = if places.len() == 1 { "" } else { "es" };
        let (made, added, within) = match form {
            Form::Implicit => (
                format!("left `{name}` without a constructor that takes no arguments"),
                "an implicit `super()`".to_string(),
                format!("in the subclass{es}"),
            ),
            Form::Explicit => (
                changed(),
                format!("`super(..)` with {}", passed()),
                format!("in the subclass{es}"),
            ),
            Form::Anonymous => (
                changed(),
                format!("`new {name}(..) {{}}` with {}", passed()),
                "in".to_string(),
            ),
            Form::Method => {
                let method = self.method.as_ref()?;
                (
                    format!(
                        "changed `{method}` of `{name}` to take {}",
                        describe(&self.new)
                    ),
                    format!("`super.{method}(..)` with {}", passed()),
                    "in".to_string(),
                )
            }
        };
        Some(format!(
            "{side} {made}, but {other} added {added} {within} {}",
            places.join(", ")
        ))
    }
}

/// The classes `candidate` names whose constructors, or method, its side alone
/// gave other numbers of parameters, which the merge kept. `None` if a version
/// can't be read.
fn recounted(reader: &mut Reader, candidate: &Candidate) -> Option<Vec<Target>> {
    let &Candidate {
        file,
        class: name,
        method,
        side,
    } = candidate;
    let base = reader.read(file, BASE)?;
    let changed = reader.read(file, side.version())?;
    let other = reader.read(file, side.other().version())?;
    let merged = reader.read(file, MERGED)?;
    let versions = [&base, &changed, &other, &merged];
    let mut out = Vec::new();
    for ty in base.types.iter().filter(|ty| ty.name == name) {
        let counts = versions
            .iter()
            .map(|v| match method {
                Some(method) => v.method_counts(&ty.path, method),
                None => v.counts(&ty.path),
            })
            .collect::<Option<Vec<_>>>();
        let Some([old, new, kept, result]) = counts.and_then(|c| <[Counts; 4]>::try_from(c).ok())
        else {
            continue;
        };
        if old == kept && old != new && new == result {
            out.push(Target {
                file,
                path: ty.path.clone(),
                name: name.to_string(),
                method: method.map(str::to_string),
                side,
                old,
                new,
                default_package: versions.iter().any(|v| v.package.is_none()),
            });
        }
    }
    Some(out)
}

// --------------------------------------------------------------- One file

/// Who can see a class, constructor or method.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    Private,
    Package,
    /// `protected` or `public`: any subclass.
    Subclass,
}

struct Constructor {
    /// As in [`Counts`].
    parameters: (usize, bool),
    access: Access,
}

struct Method<'a> {
    name: &'a str,
    /// As in [`Counts`]; `None` for a form not known.
    parameters: Option<(usize, bool)>,
    access: Access,
    /// Whether `super.name(..)` may call it as an instance method: it is neither
    /// `static` nor `abstract`.
    callable: bool,
}

/// How a subclass calls a constructor or a method of its superclass.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Call {
    /// `super(..)` with that many arguments.
    Explicit(usize),
    /// None is written, which means `super()`.
    Implicit,
    /// `new A(..) {}` with that many arguments.
    Anonymous(usize),
    /// `super.run(..)` with that many arguments.
    Method(usize),
}

impl Call {
    fn arguments(self) -> usize {
        match self {
            Call::Explicit(n) | Call::Anonymous(n) | Call::Method(n) => n,
            Call::Implicit => 0,
        }
    }

    fn form(self) -> Form {
        match self {
            Call::Implicit => Form::Implicit,
            Call::Explicit(_) => Form::Explicit,
            Call::Anonymous(_) => Form::Anonymous,
            Call::Method(_) => Form::Method,
        }
    }
}

/// A [`Call`] without its arguments. Each form has its own finding.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Form {
    Implicit,
    Explicit,
    Anonymous,
    Method,
}

/// A type one version of a file declares.
struct Type<'a> {
    /// Empty for a body without a name.
    name: &'a str,
    /// `Outer.Inner`
    path: String,
    /// Whether it is a class with a name, no enum or record.
    is_class: bool,
    top_level: bool,
    outer: Option<usize>,
    /// Of an anonymous class, from its `new` on.
    range: Range<usize>,
    /// Where its simple name reaches it.
    scope: Range<usize>,
    /// The simple names of its supertypes; `None` for a form not read.
    supers: Vec<Option<&'a str>>,
    /// The simple name after a class's `extends` or an anonymous class's `new`,
    /// if that is a plain one.
    superclass: Option<&'a str>,
    access: Access,
    /// Whether Lombok may generate a constructor.
    generates: bool,
    constructors: Vec<Constructor>,
    /// The calls of a superclass constructor and where they are: for an
    /// implicit one, the constructor or class; for an anonymous class, its `new`.
    calls: Vec<(Call, usize)>,
    methods: Vec<Method<'a>>,
    /// Each `super.run(..)` in its own body: the name, the number of arguments,
    /// where it is.
    super_calls: Vec<(&'a str, usize, usize)>,
    /// Whether Lombok may generate methods.
    adds_methods: bool,
}

/// What one version of a file declares.
#[derive(Default)]
struct JavaFile<'a> {
    /// The source tree the file is in; `None` without a path.
    root: Option<&'a str>,
    package: Option<&'a str>,
    /// Single imports: the simple name, the full path.
    imports: Vec<(&'a str, &'a str)>,
    type_params: HashSet<&'a str>,
    types: Vec<Type<'a>>,
}

impl<'a> JavaFile<'a> {
    /// Version `v` of `f`. `None` if it has no tree, a syntax error, or a
    /// declaration that can't be read.
    fn read(f: &FileAnalysis<'a>, v: usize) -> Option<Self> {
        let src: &'a str = f.src.get(v)?;
        let tree = f.tree(v)?;
        let tree: &Tree = &tree;
        if tree.root_node().has_error() {
            return None;
        }
        let mut out = JavaFile::default();
        // The types around the current node, innermost last.
        let mut around: Vec<usize> = Vec::new();
        let mut readable = true;
        walk(tree, |node| {
            while around
                .last()
                .and_then(|&t| out.types.get(t))
                .is_some_and(|ty| node.start_byte() >= ty.range.end)
            {
                around.pop();
            }
            let within = around.last().copied();
            if is_type(node) {
                let index = out.types.len();
                match declared(node, src, &out.types, within) {
                    Some(ty) => {
                        out.types.push(ty);
                        around.push(index);
                    }
                    None => readable = false,
                }
                return;
            }
            readable &= out.visit(node, src, within).is_some();
        });
        for ty in &mut out.types {
            if ty.is_class && ty.constructors.is_empty() {
                ty.constructors.push(Constructor {
                    parameters: (0, false),
                    access: ty.access,
                });
                ty.calls.push((Call::Implicit, ty.range.start));
            }
            if ty.generates {
                ty.calls.retain(|(call, _)| *call != Call::Implicit);
            }
        }
        out.root = f.path.map(|p| source_root(p, out.package));
        readable.then_some(out)
    }

    /// Add what `node` itself declares; `None` if it can't be read.
    fn visit(&mut self, node: Node, src: &'a str, within: Option<usize>) -> Option<()> {
        match node.kind() {
            "package_declaration" => self.package = Some(text(path(node)?, src)?),
            "import_declaration" => self.imports.extend(import(node, src)),
            "type_parameter" => {
                let name = children(node)
                    .into_iter()
                    .find(|c| c.kind() == "type_identifier")?;
                self.type_params.insert(text(name, src)?);
            }
            "constructor_declaration" => {
                let ty = self.types.get_mut(within?)?;
                ty.constructors.push(Constructor {
                    parameters: parameters(node.child_by_field_name("parameters")?)?,
                    access: access(node, false),
                });
                let body = children(node.child_by_field_name("body")?);
                let written = body
                    .iter()
                    .find(|c| c.kind() == "explicit_constructor_invocation");
                match written {
                    None => ty.calls.push((Call::Implicit, node.start_byte())),
                    Some(call) if call.child_by_field_name("constructor")?.kind() == "super" => {
                        let count = arguments(call.child_by_field_name("arguments")?);
                        ty.calls.push((Call::Explicit(count), call.start_byte()));
                    }
                    Some(_) => {} // `this(..)`
                }
            }
            "method_declaration" | "method_invocation" | "marker_annotation" | "annotation" => {
                // Unlike above, what is not understood here is only left out.
                if let Some(ty) = within.and_then(|t| self.types.get_mut(t)) {
                    ty.add_member(node, src);
                }
            }
            _ => {}
        }
        Some(())
    }

    /// The constructors of the class at `path`, if that is the only type there
    /// and Lombok generates none.
    fn counts(&self, path: &str) -> Option<Counts> {
        let mut found = self.types.iter().filter(|ty| ty.path == path);
        let ty = found.next().filter(|_| found.next().is_none())?;
        let known = ty.is_class && !ty.generates;
        known.then(|| ty.constructors.iter().map(|c| c.parameters).collect())
    }

    /// The parameters of the method `name` of the class at `path`, if that is the
    /// only type there, declares only one of that name, which is an instance
    /// method without varargs, and Lombok generates none.
    fn method_counts(&self, path: &str, name: &str) -> Option<Counts> {
        let mut found = self.types.iter().filter(|ty| ty.path == path);
        let ty = found.next().filter(|_| found.next().is_none())?;
        let mut methods = ty.methods.iter().filter(|m| m.name == name);
        let method = methods.next().filter(|_| methods.next().is_none())?;
        let parameters = method.parameters.filter(|(_, varargs)| !varargs)?;
        let known = ty.is_class && !ty.adds_methods && method.callable;
        known.then(|| Counts::from([parameters]))
    }

    /// The top-level type that type `t` is in, or is.
    fn top(&self, mut t: usize) -> Option<usize> {
        while let Some(outer) = self.types.get(t)?.outer {
            t = outer;
        }
        Some(t)
    }
}

impl<'a> Type<'a> {
    /// Add the method, `super.run(..)` or Lombok annotation that `node`, in the
    /// type's own body or before it, is.
    fn add_member(&mut self, node: Node, src: &'a str) {
        let Some(name) = node
            .child_by_field_name("name")
            .and_then(|name| text(name, src))
        else {
            return;
        };
        match node.kind() {
            "method_declaration" => self.methods.push(Method {
                name,
                parameters: node.child_by_field_name("parameters").and_then(parameters),
                access: access(node, false),
                callable: !modifiers(node)
                    .iter()
                    .any(|m| matches!(m.kind(), "static" | "abstract")),
            }),
            "method_invocation" => {
                // The object of `U.super.run(..)` is `U`.
                let object = node.child_by_field_name("object");
                let list = node.child_by_field_name("arguments");
                if let (Some("super"), Some(list)) = (object.map(|o| o.kind()), list) {
                    let call = (name, arguments(list), node.start_byte());
                    self.super_calls.push(call);
                }
            }
            _ => self.adds_methods |= is_one_of(name, LOMBOK_METHODS),
        }
    }
}

/// Whether the name of an annotation, maybe qualified, is one of `known`.
fn is_one_of(name: &str, known: &[&str]) -> bool {
    name.rsplit('.')
        .next()
        .is_some_and(|name| known.contains(&name.trim()))
}

fn is_type(node: Node) -> bool {
    match node.kind() {
        "class_declaration"
        | "record_declaration"
        | "enum_declaration"
        | "interface_declaration"
        | "annotation_type_declaration" => true,
        "class_body" => node
            .parent()
            .is_some_and(|p| matches!(p.kind(), "object_creation_expression" | "enum_constant")),
        _ => false,
    }
}
/// The type `node` declares, or whose body it is when that has no name.
fn declared<'a>(
    node: Node,
    src: &'a str,
    types: &[Type<'a>],
    outer: Option<usize>,
) -> Option<Type<'a>> {
    let parent = node.parent()?;
    let around = match outer {
        Some(t) => Some(types.get(t)?),
        None => None,
    };
    let name = match node.kind() {
        "class_body" => "",
        _ => text(node.child_by_field_name("name")?, src)?,
    };
    let is_class = node.kind() == "class_declaration";
    let supers = supers(node, parent, src);
    // Outside any type, `new A() {}` has no path to compare it by.
    let is_anonymous = node.kind() == "class_body"
        && parent.kind() == "object_creation_expression"
        && outer.is_some();
    let superclass = if is_anonymous {
        supers.first().copied().flatten()
    } else {
        children(node)
            .into_iter()
            .find(|c| is_class && c.kind() == "superclass")
            .and_then(|c| children(c).into_iter().find(Node::is_named))
            .and_then(|c| simple_type(c, src))
    };
    let calls = parent
        .child_by_field_name("arguments")
        .filter(|_| is_anonymous)
        .map(|list| (Call::Anonymous(arguments(list)), parent.start_byte()))
        .into_iter()
        .collect();
    let generates = modifiers(node).into_iter().any(|m| {
        m.child_by_field_name("name")
            .and_then(|n| text(n, src))
            .is_some_and(|n| is_one_of(n, LOMBOK_CONSTRUCTORS))
    });
    let in_interface = matches!(parent.kind(), "interface_body" | "annotation_type_body");
    Some(Type {
        name,
        path: around.map_or(name.to_string(), |o| format!("{}.{name}", o.path)),
        is_class,
        top_level: parent.kind() == "program",
        outer,
        // The types an anonymous class declares are not in scope at its `new`.
        range: if is_anonymous { parent } else { node }.start_byte()..node.end_byte(),
        scope: match parent.kind() {
            "program" | "class_body" | "interface_body" | "annotation_type_body" => {
                parent.byte_range()
            }
            "enum_body_declarations" => parent.parent()?.byte_range(),
            // A local type, from its declaration on.
            _ => node.start_byte()..parent.end_byte(),
        },
        supers,
        superclass,
        access: access(node, in_interface),
        generates,
        constructors: Vec::new(),
        calls,
        methods: Vec::new(),
        super_calls: Vec::new(),
        adds_methods: false,
    })
}

fn modifiers(node: Node) -> Vec<Node> {
    children(node)
        .into_iter()
        .filter(|c| c.kind() == "modifiers")
        .flat_map(children)
        .collect()
}

fn access(node: Node, in_interface: bool) -> Access {
    let written = modifiers(node).into_iter().find_map(|m| match m.kind() {
        "private" => Some(Access::Private),
        "protected" | "public" => Some(Access::Subclass),
        _ => None,
    });
    written.unwrap_or(match in_interface {
        true => Access::Subclass,
        false => Access::Package,
    })
}

/// The parameters of a constructor or method, as in [`Counts`]; `None` for a form not
/// known.
fn parameters(list: Node) -> Option<(usize, bool)> {
    let (mut fixed, mut varargs) = (0, false);
    for p in children(list).into_iter().filter(Node::is_named) {
        match p.kind() {
            "formal_parameter" => fixed += 1,
            "spread_parameter" => varargs = true,
            "receiver_parameter" => {}
            _ => return None,
        }
    }
    Some((fixed, varargs))
}

/// How many arguments a list has; comments, which the tree also names, are not
/// among them.
fn arguments(list: Node) -> usize {
    children(list).iter().filter(|c| c.is_named()).count()
}

/// The supertypes that `node`, a type below `parent`, names. The body of an
/// enum constant names none: its supertype is the enum around it.
fn supers<'a>(node: Node, parent: Node, src: &'a str) -> Vec<Option<&'a str>> {
    if node.kind() == "class_body" {
        if parent.kind() == "enum_constant" {
            return Vec::new();
        }
        // `outer.new I() {}` names a member of the type of `outer`.
        let plain = children(parent).first().is_some_and(|c| c.kind() == "new");
        let ty = parent.child_by_field_name("type").filter(|_| plain);
        return vec![ty.and_then(|n| simple_type(n, src))];
    }
    let mut out = Vec::new();
    for child in children(node) {
        let lists = match child.kind() {
            "superclass" => vec![child],
            "super_interfaces" | "extends_interfaces" => children(child)
                .into_iter()
                .filter(|c| c.kind() == "type_list")
                .collect(),
            _ => continue,
        };
        for ty in lists.into_iter().flat_map(children) {
            if ty.is_named() {
                out.push(simple_type(ty, src));
            }
        }
    }
    out
}
/// The simple name of a type written `K` or `K<..>`.
fn simple_type<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    let node = match node.kind() {
        "generic_type" => children(node).into_iter().next()?,
        _ => node,
    };
    let name = text(node, src)?;
    (node.kind() == "type_identifier" && name != "var").then_some(name)
}
// ----------------------------------------------------------------- Syntax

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
/// The simple name an import binds and its path; `None` for `a.*`.
fn import<'a>(node: Node, src: &'a str) -> Option<(&'a str, &'a str)> {
    if children(node).iter().any(|c| c.kind() == "asterisk") {
        return None;
    }
    let path = path(node)?;
    let name = path.child_by_field_name("name").unwrap_or(path);
    Some((text(name, src)?, text(path, src)?))
}
/// The name in a `package` or `import` declaration.
fn path(node: Node) -> Option<Node> {
    children(node)
        .into_iter()
        .find(|c| matches!(c.kind(), "identifier" | "scoped_identifier"))
}
// -------------------------------------------------------------- All files

/// Reads each distinct version of a file once.
struct Reader<'f, 'a> {
    files: &'f [&'f FileAnalysis<'a>],
    /// By file and version.
    read: Vec<[Option<Rc<JavaFile<'a>>>; 4]>,
}

impl<'f, 'a> Reader<'f, 'a> {
    fn new(files: &'f [&'f FileAnalysis<'a>]) -> Self {
        let read = files.iter().map(|_| Default::default()).collect();
        Reader { files, read }
    }

    /// `None` if that version can't be read.
    fn read(&mut self, file: usize, v: usize) -> Option<Rc<JavaFile<'a>>> {
        let f = self.files.get(file)?;
        let read = self.read.get_mut(file)?;
        let same = read
            .iter()
            .zip(&f.src)
            .find_map(|(done, src)| done.as_ref().filter(|_| *src == f.src[v]));
        let out = match same {
            Some(done) => Rc::clone(done),
            None => Rc::new(JavaFile::read(f, v)?),
        };
        *read.get_mut(v)? = Some(Rc::clone(&out));
        Some(out)
    }
}

/// A call of a superclass constructor or method.
struct Site {
    file: usize,
    /// The subclass: its index in the file, its path, which for an anonymous one
    /// is that of the type around it and a `.`.
    ty: usize,
    path: String,
    call: Call,
    at: usize,
}

impl Site {
    /// Whether both are the same call of the same class, in any version.
    fn is_like(&self, other: &Site) -> bool {
        self.file == other.file && self.path == other.path && self.call == other.call
    }
}

/// One version of all Java files of the merge.
struct Version<'a> {
    files: Vec<Rc<JavaFile<'a>>>,
    /// Every type with a name: its file, its index there.
    by_name: HashMap<&'a str, Vec<(usize, usize)>>,
}

impl<'a> Version<'a> {
    /// `None` if a file can't be read.
    fn new(reader: &mut Reader<'_, 'a>, v: usize) -> Option<Self> {
        let mut out = Version {
            files: Vec::with_capacity(reader.files.len()),
            by_name: HashMap::new(),
        };
        for i in 0..reader.files.len() {
            let file = reader.read(i, v)?;
            for (t, ty) in file.types.iter().enumerate() {
                if !ty.name.is_empty() {
                    out.by_name.entry(ty.name).or_default().push((i, t));
                }
            }
            out.files.push(file);
        }
        Some(out)
    }

    /// The calls of the constructors, or the method, of `target` by its certain
    /// subclasses.
    fn calls(&self, target: &Target) -> Vec<Site> {
        let mut out = Vec::new();
        for (file, here) in self.files.iter().enumerate() {
            for (t, ty) in here.types.iter().enumerate() {
                if ty.superclass != Some(target.name.as_str())
                    || !self.extends(file, t, target).unwrap_or(false)
                {
                    continue;
                }
                let site = |(call, at)| Site {
                    file,
                    ty: t,
                    path: ty.path.clone(),
                    call,
                    at,
                };
                match &target.method {
                    None => out.extend(ty.calls.iter().copied().map(site)),
                    Some(method) => {
                        let calls = ty.super_calls.iter().filter(|c| c.0 == method);
                        out.extend(calls.map(|&(_, n, at)| site((Call::Method(n), at))));
                    }
                }
            }
        }
        out
    }

    /// Whether the superclass of type `t` of `file` is `target`; `None` if that
    /// is not certain.
    fn extends(&self, file: usize, t: usize, target: &Target) -> Option<bool> {
        let ty = self.files.get(file)?.types.get(t)?;
        // As the `extends` clause or `new` sees it: what the subclass itself
        // declares or inherits is not in scope there.
        let (to, found) = self.lookup(file, ty.superclass?, ty.range.start)?;
        let mut around = ty.outer;
        while let Some(o) = around {
            self.shows_supers(file, o)?;
            around = self.files.get(file)?.types.get(o)?.outer;
        }
        let path = &self.files.get(to)?.types.get(found)?.path;
        Some(to == target.file && *path == target.path)
    }

    /// `None` unless `target` has a constructor, or its method, here that `site`
    /// may use and that takes its arguments.
    fn reaches(&self, target: &Target, site: &Site) -> Option<()> {
        let (here, there) = (self.files.get(site.file)?, self.files.get(target.file)?);
        let t = there.types.iter().position(|ty| ty.path == target.path)?;
        let visible = |access: Access| match access {
            // Anywhere in the same top-level class.
            Access::Private => site.file == target.file && here.top(site.ty) == there.top(t),
            Access::Package => here.package == there.package,
            Access::Subclass => true,
        };
        let ty = there.types.get(t)?;
        let fits = |parameters, access| takes(parameters, site.call.arguments()) && visible(access);
        let found = match &target.method {
            None => ty.constructors.iter().any(|c| fits(c.parameters, c.access)),
            Some(name) => ty
                .methods
                .iter()
                .filter(|m| m.name == name)
                .any(|m| m.parameters.is_some_and(|p| fits(p, m.access))),
        };
        found.then_some(())
    }

    /// `None` if the class of `target` may inherit a method with the name of the
    /// one followed: a supertype has one, may get one from Lombok, or is not
    /// shown by the merge. Constructors are not inherited.
    fn is_sole(&self, target: &Target) -> Option<()> {
        let Some(name) = &target.method else {
            return Some(());
        };
        let types = &self.files.get(target.file)?.types;
        let t = types.iter().position(|ty| ty.path == target.path)?;
        self.shows_supers(target.file, t)?;
        let mut todo = vec![(target.file, t)];
        let mut seen = HashSet::from([(target.file, t)]);
        while let Some((file, t)) = todo.pop() {
            let ty = self.files.get(file)?.types.get(t)?;
            for sup in &ty.supers {
                let (file, t) = self.lookup(file, (*sup)?, ty.range.start)?;
                if !seen.insert((file, t)) {
                    continue;
                }
                let sup = self.files.get(file)?.types.get(t)?;
                if sup.adds_methods || sup.methods.iter().any(|m| m.name == name) {
                    return None;
                }
                todo.push((file, t));
            }
        }
        Some(())
    }

    /// `None` unless the merge shows every supertype of type `t` of `file`.
    ///
    /// Any member type they have is then in `by_name`, where
    /// [`lookup`](Self::lookup) needs it to be the only one of its name. The types around
    /// each of them must be shown as well: a member type those inherit would
    /// hide the supertype `lookup` finds.
    fn shows_supers(&self, file: usize, t: usize) -> Option<()> {
        if self.files.get(file)?.types.get(t)?.supers.is_empty() {
            return Some(());
        }
        let mut todo = vec![(file, t)];
        let mut seen = HashSet::from([(file, t)]);
        while let Some((file, t)) = todo.pop() {
            let ty = self.files.get(file)?.types.get(t)?;
            let mut next: Vec<(usize, usize)> = ty.outer.map(|o| (file, o)).into_iter().collect();
            for sup in &ty.supers {
                next.push(self.lookup(file, (*sup)?, ty.range.start)?);
            }
            todo.extend(next.into_iter().filter(|n| seen.insert(*n)));
        }
        Some(())
    }

    /// The type of the merge that `name` means at `at` in `file`, if that is
    /// certain once no type around `at` inherits another one.
    fn lookup(&self, file: usize, name: &str, at: usize) -> Option<(usize, usize)> {
        let &[(to, t)] = self.by_name.get(name)?.as_slice() else {
            return None;
        };
        let (here, there) = (self.files.get(file)?, self.files.get(to)?);
        let ty = there.types.get(t)?;
        if here.type_params.contains(name) {
            return None;
        }
        if to == file {
            return ty.scope.contains(&at).then_some((to, t));
        }
        if !ty.top_level || !sees(here.root?, there.root?) {
            return None;
        }
        let mut imports = here.imports.iter().filter(|i| i.0 == name).peekable();
        let found = match (here.package, there.package) {
            (Some(_), Some(package)) if imports.peek().is_some() => {
                let full = format!("{package}.{name}");
                imports.all(|i| i.1 == full)
            }
            (Some(from), Some(package)) => from == package,
            // No import names a type of the default package.
            (None, None) => imports.peek().is_none(),
            _ => false,
        };
        found.then_some((to, t))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    #[test]
    fn constructor_heads_are_seen_in_the_text() {
        for (text, want) in [
            ("class A { A(int n) {} }", &["(int n"][..]),
            ("A (B b) {} A() {}", &["(", "(B b"]),
            ("A(@N(1) int n, int m)", &["(@N(1) int n, int m"]),
            ("new A(1); new\n A(2); renew A(3)", &["(3"]),
            ("BA(1) A2(1) éA(1) $A(1) A.b(1) A", &[]),
            ("A(é", &["(é"]),
            ("A(", &["("]),
            ("", &[]),
        ] {
            assert_eq!(heads(text, "A"), want, "{text:?}");
        }
        let text = "class B extends A {} class C<T extends\n D<T>> extends é extends";
        assert_eq!(extended(text).collect::<Vec<_>>(), ["A", "D", "é"]);
    }

    #[test]
    fn created_names_are_seen_in_the_text() {
        let text = "new A() {}; new\n B<>(1); renew C(); new_ D(); new p.E(); new int[1]; new";
        let want = ["A", "B", "p", "int"];
        assert_eq!(created(text).collect::<Vec<_>>(), want);
    }

    /// The findings, and whether a dropped tree was parsed again.
    fn cost(files: &[[&str; 4]]) -> (usize, bool) {
        let files: Vec<FileAnalysis> = files
            .iter()
            .zip(["A.java", "S.java"])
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
    fn trees_are_read_only_after_a_constructor_and_a_subclass_changed() {
        const NONE: &str = "class A {\n    A() {}\n}\n";
        const ONE: &str = "class A {\n    A(int n) {}\n}\n";
        const BODY: &str = "class A {\n    A() { run(1); }\n    void run(int n) {}\n}\n";
        const SUB: &str = "class S extends A {\n}\n";
        const OTHER: &str = "class S extends B {\n}\n";
        let sub = ["", "", SUB, SUB];
        let a = [NONE, ONE, NONE, ONE];
        assert_eq!(cost(&[a, sub]), (1, true));
        for (name, files) in [
            (
                "a constructor's body and a method",
                [[NONE, BODY, NONE, BODY], sub],
            ),
            ("a new class", [["", ONE, "", ONE], sub]),
            ("a subclass of another class", [a, ["", "", OTHER, OTHER]]),
            ("a subclass on the same side", [a, ["", SUB, "", SUB]]),
            ("an old subclass", [a, [SUB, SUB, SUB, SUB]]),
        ] {
            assert_eq!(cost(&files), (0, false), "{name}");
        }
    }

    #[test]
    fn trees_are_read_for_a_new_anonymous_subclass() {
        const NONE: &str = "class A {\n    A() {}\n}\n";
        const ONE: &str = "class A {\n    A(int n) {}\n}\n";
        const NEW: &str = "class S {\n    Object o = new A() { };\n}\n";
        let a = [NONE, ONE, NONE, ONE];
        assert_eq!(cost(&[a, ["", "", NEW, NEW]]), (1, true));
        assert_eq!(cost(&[a, [NEW, NEW, NEW, NEW]]), (0, false));
    }

    #[test]
    fn super_methods_are_seen_in_the_text() {
        for (text, want) in [
            ("super.run(1); super . go\n (2)", &["go", "run"][..]),
            ("super.run(1); U.super.run()", &["run"]),
            ("super(1); super.n; super::run; super.<T>run(1)", &[]),
            ("supper.run(1); superb.run(1); my_super.run(1)", &[]),
            ("super.wait(1); super.toString()", &[]),
            ("super.\u{e9}(1); super.run", &["\u{e9}"]),
            ("super.(", &[]),
            ("super", &[]),
        ] {
            let got: Vec<&str> = super_methods(text).into_iter().collect();
            assert_eq!(got, want, "{text:?}");
        }
    }

    #[test]
    fn method_heads_are_seen_in_the_text() {
        for (text, want) in [
            ("void run(int n) {}", &["(int n"][..]),
            (
                "int[] run() {} List<T> run (@N(1) T t)",
                &["(", "(@N(1) T t"],
            ),
            ("run(1); this.run(2); (run(3)); a = run(4)", &[]),
            ("() -> run(1); return run(2); else run(3); do run(4)", &[]),
            ("yield run(1); assert run(2); throw run(3); new run(4)", &[]),
            ("void rerun(int n) {} void run2() {}", &[]),
            ("run(1)", &[]),
            ("", &[]),
        ] {
            assert_eq!(declared_heads(text, "run"), want, "{text:?}");
        }
    }

    #[test]
    fn trees_are_read_only_after_a_method_and_its_super_call_changed() {
        const ONE: &str = "class A {\n    void run(int n) {}\n}\n";
        const TWO: &str = "class A {\n    void run(int n, int m) {}\n}\n";
        const BODY: &str = "class A {\n    void run(int n) { n++; }\n}\n";
        const CALL: &str = "class A {\n    void run(int n) {}\n    void go() { run(1); }\n}\n";
        const CALL2: &str = "class A {\n    void run(int n) {}\n    void go() { run(2); }\n}\n";
        const SUB: &str = "class S extends A {\n    void go() { super.run(1); }\n}\n";
        const NO_CALL: &str = "class S extends A {\n    void go() { run(1); }\n}\n";
        const OTHER: &str = "class S extends B {\n    void go() { super.run(1); }\n}\n";
        let sub = ["", "", SUB, SUB];
        let a = [ONE, TWO, ONE, TWO];
        assert_eq!(cost(&[a, sub]), (1, true));
        for (name, files) in [
            ("a body", [[ONE, BODY, ONE, BODY], sub]),
            ("a call of the method", [[CALL, CALL2, CALL, CALL2], sub]),
            ("no super.run", [a, ["", "", NO_CALL, NO_CALL]]),
            ("a subclass of another class", [a, ["", "", OTHER, OTHER]]),
            ("an old subclass", [a, [SUB, SUB, SUB, SUB]]),
        ] {
            assert_eq!(cost(&files), (0, false), "{name}");
        }
    }
}
