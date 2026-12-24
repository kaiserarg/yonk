//! A Java import of a class the other side moved to another package: one side
//! turns `p.K` into `q.K`, the other adds `import p.K`. The edits are in
//! different files, so the merge is clean, and the result doesn't compile. It
//! is reported as a [`FindingKind::BrokenReference`]
//! ([`super::broken_references`] can't see it: the merge still defines `K`).
//!
//! # What counts
//!
//! A top-level class, interface, enum, record or annotation type moved when
//! base and the other side declare it in `p`, neither the moving side nor the
//! merge does, and it has exactly one new package there.
//!
//! An import counts when the other side added it to the file and the merge
//! kept it: `import p.K`, `import static p.K.*`, or `import static p.K.m`
//! where `m` is a static member written in `K` itself, before and after the
//! move. `import p.*`, and any import of a nested type, is never reported.
//!
//! Anything uncertain reports nothing:
//!
//! - a Java file that mentions `K` has a syntax error, declares `K` in a
//!   package that can't be read, or could not be analyzed at all, or a file in
//!   another language mentions `K` (Kotlin can declare it);
//! - the moving side itself still imports `p.K`: it was broken already, or a
//!   file the merge doesn't show declares the class;
//! - the import is in another source tree than the class was, unless it is a
//!   test of the same module (`src/test/java` and `src/main/java`): that tree
//!   may see another `p.K`.
//!
//! # Known limits
//!
//! The check sees only the files of the merge, and `yonk check` passes only
//! those a side changed. An unchanged `p.K` in another source tree is not among
//! them, so an import that still resolves there is reported: a false alarm.
//! Fixing that needs a way to list files in [`super::RepoFiles`], whose `read`
//! only answers for paths that are known already.
//!
//! # Cost
//!
//! Only the entities of the Java files a side changed are read, unless a class
//! left one package for another. Trees are read only for files where the other
//! side changed the imports and names such a class in them.

use super::{
    mentions, strip_dup_suffix, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS,
    THEIRS,
};
use crate::EntityKind;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use tree_sitter::Node;

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let files: Vec<&FileAnalysis> = files
        .iter()
        .filter(|f| f.lang.name() == "java" && f.path.is_some())
        .collect();
    if files.len() < 2 {
        return;
    }
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let moves = moved(&files, side);
        if moves.is_empty() {
            continue;
        }
        let merge = Merge {
            files: &files,
            opaque,
            side,
        };
        // Whether a move is certain, once an import asks for it.
        let mut certain: HashMap<(&str, &str), bool> = HashMap::new();
        for f in &files {
            for (mv, import) in merge.added(f, &moves).unwrap_or_default() {
                let sure = *certain
                    .entry((&mv.from, mv.name))
                    .or_insert_with(|| merge.is_certain(mv));
                if sure && merge.breaks(f, mv, &import) == Some(true) {
                    report(f, side, mv, &import, out);
                }
            }
        }
    }
}

/// Add the finding, unless the file has one about the class already.
fn report(f: &FileAnalysis, side: MergeSide, mv: &Move, import: &Import, out: &mut Vec<Finding>) {
    let reported = out.iter().any(|o| {
        o.kind == FindingKind::BrokenReference && o.path.as_deref() == f.path && o.symbol == mv.name
    });
    if reported {
        return;
    }
    out.push(Finding {
        path: f.path.map(str::to_string),
        kind: FindingKind::BrokenReference,
        symbol: mv.name.to_string(),
        side: Some(side),
        message: format!(
            "{} moved `{}.{}` to `{}.{}`, but {} added `{}`",
            side.name(),
            mv.from,
            mv.name,
            mv.to,
            mv.name,
            side.other().name(),
            import.written(),
        ),
    });
}

/// A top-level class that one side moved between packages.
#[derive(Debug, PartialEq, Eq)]
struct Move<'a> {
    name: &'a str,
    from: String,
    to: String,
    /// The files that declare `from.name` on the other side.
    old: Vec<usize>,
    /// The files that declare `to.name` in the merge.
    new: Vec<usize>,
}

/// One declaration of a class: the version, the file and its package.
type Declared = (usize, usize, Option<String>);

/// The classes `side` moved, by name. Reads no tree.
fn moved<'f>(files: &[&'f FileAnalysis], side: MergeSide) -> BTreeMap<&'f str, Vec<Move<'f>>> {
    let (x, y) = (side.version(), side.other().version());
    let mut lost = BTreeSet::new();
    let mut gained = BTreeSet::new();
    for f in files.iter().filter(|f| f.src[x] != f.src[BASE]) {
        let [before, after] = [BASE, x].map(|v| {
            let package = package_of(f, v).filter(|p| !p.is_empty());
            let names = package.iter().flat_map(|p| {
                let each = classes(f, v);
                each.map(move |name| (name, p.clone()))
            });
            names.collect::<BTreeSet<_>>()
        });
        lost.extend(before.difference(&after).cloned());
        gained.extend(after.difference(&before).cloned());
    }
    lost.retain(|(name, from)| gained.iter().any(|(n, to)| n == name && to != from));
    let mut out: BTreeMap<&str, Vec<Move>> = BTreeMap::new();
    if lost.is_empty() {
        return out;
    }

    // Every declaration of those names.
    let names: BTreeSet<&str> = lost.iter().map(|(name, _)| *name).collect();
    let mut declared: HashMap<&str, Vec<Declared>> = HashMap::new();
    for (i, f) in files.iter().enumerate() {
        for v in [BASE, OURS, THEIRS, MERGED] {
            for name in classes(f, v).filter(|n| names.contains(n)) {
                let entry = declared.entry(name).or_default();
                entry.push((v, i, package_of(f, v)));
            }
        }
    }
    for (name, from) in lost {
        let Some(all) = declared.get(name) else {
            continue;
        };
        if all.iter().any(|(_, _, package)| package.is_none()) {
            continue;
        }
        let within = |v: usize, package: &str| -> Vec<usize> {
            let each = all.iter();
            each.filter(|(at, _, p)| *at == v && p.as_deref() == Some(package))
                .map(|(_, i, _)| *i)
                .collect()
        };
        let old = within(y, &from);
        if old.is_empty() || !within(x, &from).is_empty() || !within(MERGED, &from).is_empty() {
            continue;
        }
        let mut homes = gained.iter().filter_map(|(n, to)| {
            let new = within(MERGED, to);
            (*n == name && !new.is_empty() && within(BASE, to).is_empty()).then_some((to, new))
        });
        let (Some((to, new)), None) = (homes.next(), homes.next()) else {
            continue;
        };
        out.entry(name).or_default().push(Move {
            name,
            from,
            to: to.clone(),
            old,
            new,
        });
    }
    out
}

struct Merge<'m, 'a> {
    files: &'m [&'m FileAnalysis<'a>],
    opaque: &'m [&'m str],
    /// The side that moved the classes.
    side: MergeSide,
}

impl Merge<'_, '_> {
    /// The imports of a moved class that the other side added to `f` and the
    /// merge has. `None` if they can't be read.
    fn added<'s>(
        &self,
        f: &FileAnalysis,
        moves: &'s BTreeMap<&str, Vec<Move<'s>>>,
    ) -> Option<Vec<(&'s Move<'s>, Import)>> {
        let y = self.side.other().version();
        if f.src[y] == f.src[BASE] || import_text(f, y).eq(import_text(f, BASE)) {
            return Some(Vec::new());
        }
        let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
        let named = import_text(f, y)
            .flat_map(|text| text.split(|c| !is_word(c)))
            .any(|word| moves.contains_key(word));
        if !named {
            return Some(Vec::new());
        }
        let (old, new) = (imports(f, BASE)?, imports(f, y)?);
        let mut out = Vec::new();
        for import in imports(f, MERGED)? {
            if old.contains(&import) || !new.contains(&import) {
                continue;
            }
            let mv = moves.values().flatten().find(|mv| import.reaches(mv));
            out.extend(mv.map(|mv| (mv, import)));
        }
        Some(out)
    }

    /// Whether nothing suggests that `from.name` is still there.
    fn is_certain(&self, mv: &Move) -> bool {
        let x = self.side.version();
        !self.opaque.iter().any(|text| mentions(text, mv.name))
            && self.files.iter().all(|f| {
                let unreadable =
                    |v: usize| !f.tree_ok(v) && f.src.get(v).is_some_and(|s| s.contains(mv.name));
                !(BASE..=MERGED).any(unreadable) && !still_imports(f, x, mv)
            })
    }

    /// Whether `import`, in `f`, meant the class that moved, and a member that
    /// moved with it. `None` if that can't be read.
    fn breaks(&self, f: &FileAnalysis, mv: &Move, import: &Import) -> Option<bool> {
        let y = self.side.other().version();
        let here = package_of(f, y)?;
        let here = source_root(f.path?, &here);
        let old = mv.old.iter().filter_map(|&i| self.files.get(i));
        let old: Vec<_> = old
            .filter(|k| {
                let root = k.path.map(|path| source_root(path, &mv.from));
                root.is_some_and(|root| sees(here, root))
            })
            .collect();
        if old.is_empty() {
            return Some(false);
        }
        let Some(member) = import.member(mv) else {
            return Some(true);
        };
        let mut new = mv.new.iter().filter_map(|&i| self.files.get(i));
        Some(
            old.iter()
                .all(|k| has_static(k, y, mv.name, member) == Some(true))
                && new.all(|k| has_static(k, MERGED, mv.name, member) == Some(true)),
        )
    }
}

/// Whether version `v` imports the class from its old package, or may.
fn still_imports(f: &FileAnalysis, v: usize, mv: &Move) -> bool {
    import_text(f, v).any(|text| mentions(text, mv.name))
        && imports(f, v).map_or(true, |all| all.iter().any(|i| i.reaches(mv)))
}

/// One import declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Import {
    is_static: bool,
    /// It ends in `.*`, which `path` leaves out.
    star: bool,
    path: String,
}

impl Import {
    /// Whether it names the class at its old place, or what may be a static
    /// member of it. A nested type's own import (`p.K.Inner`) does not count.
    fn reaches(&self, mv: &Move) -> bool {
        let rest = self.path.strip_prefix(mv.from.as_str());
        let rest = rest.and_then(|r| r.strip_prefix('.'));
        let Some(rest) = rest.and_then(|r| r.strip_prefix(mv.name)) else {
            return false;
        };
        match (self.is_static, self.star) {
            (false, false) | (true, true) => rest.is_empty(),
            (true, false) => rest
                .strip_prefix('.')
                .is_some_and(|m| !m.is_empty() && !m.contains('.')),
            (false, true) => false,
        }
    }

    /// The member a single static import that [`reaches`](Self::reaches) the
    /// class names.
    fn member(&self, mv: &Move) -> Option<&str> {
        if !self.is_static || self.star {
            return None;
        }
        self.path.get(mv.from.len() + mv.name.len() + 2..)
    }

    fn written(&self) -> String {
        let keyword = if self.is_static { "static " } else { "" };
        let star = if self.star { ".*" } else { "" };
        format!("import {keyword}{}{star}", self.path)
    }
}

/// The text of version `v`'s import entities.
fn import_text<'f>(f: &'f FileAnalysis, v: usize) -> impl Iterator<Item = &'f str> + 'f {
    let src = f.src[v];
    f.entities[v]
        .iter()
        .filter(|e| e.kind == EntityKind::Import)
        .filter_map(move |e| src.get(e.span.clone()))
}

/// The imports of version `v`; `None` if one can't be read.
fn imports(f: &FileAnalysis, v: usize) -> Option<Vec<Import>> {
    let src = f.src[v];
    if src.is_empty() {
        return Some(Vec::new());
    }
    if !f.tree_ok(v) {
        return None;
    }
    let tree = f.tree(v)?;
    let mut out = Vec::new();
    for node in children(tree.root_node()) {
        if node.kind() != "import_declaration" {
            continue;
        }
        let parts = children(node);
        let has = |kind: &str| parts.iter().any(|c| c.kind() == kind);
        let path = parts
            .iter()
            .find(|c| matches!(c.kind(), "identifier" | "scoped_identifier"))?;
        out.push(Import {
            is_static: has("static"),
            star: has("asterisk"),
            path: dotted(src.get(path.byte_range())?)?,
        });
    }
    Some(out)
}

/// The package version `v` declares, empty for the default one, read without
/// the tree. `None` if it can't be read.
fn package_of(f: &FileAnalysis, v: usize) -> Option<String> {
    let mut packages = f.entities[v]
        .iter()
        .filter(|e| e.kind == EntityKind::Constant && e.name == "package");
    let Some(entity) = packages.next() else {
        return Some(String::new());
    };
    // The entity may start with comments, such as a license.
    let mut text = f.src[v].get(entity.span.clone())?.trim_start();
    loop {
        text = if let Some(rest) = text.strip_prefix("//") {
            rest.split_once('\n')?.1.trim_start()
        } else if let Some(rest) = text.strip_prefix("/*") {
            rest.split_once("*/")?.1.trim_start()
        } else {
            break;
        };
    }
    let rest = text.strip_prefix("package")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    dotted(rest.split_once(';')?.0)
}

/// A dotted name without the whitespace in it; `None` if it has anything else,
/// such as a comment.
fn dotted(text: &str) -> Option<String> {
    let name: String = text.split_whitespace().collect();
    let plain = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '.');
    (!name.is_empty() && name.chars().all(plain)).then_some(name)
}

/// The names of the top-level types of version `v`.
fn classes<'f>(f: &'f FileAnalysis, v: usize) -> impl Iterator<Item = &'f str> + 'f {
    f.entities[v]
        .iter()
        .filter(|e| e.kind == EntityKind::Class)
        .map(|e| strip_dup_suffix(&e.name))
}

/// Whether the top-level type `class` of version `v` itself declares a static
/// method, field or enum constant `member` that other classes may see. A
/// nested type is no such member. `None` if the type can't be read.
fn has_static(f: &FileAnalysis, v: usize, class: &str, member: &str) -> Option<bool> {
    let tree = f.tree(v)?;
    let src = f.src[v];
    let named = |n: Node| {
        let name = n.child_by_field_name("name");
        name.and_then(|n| src.get(n.byte_range()))
    };
    let decl = children(tree.root_node())
        .into_iter()
        .find(|n| named(*n) == Some(class))?;
    let mut todo = children(decl.child_by_field_name("body")?);
    let mut found = false;
    while let Some(node) = todo.pop() {
        found |= match node.kind() {
            "enum_body_declarations" => {
                todo.extend(children(node));
                false
            }
            "enum_constant" => named(node) == Some(member),
            "method_declaration" => named(node) == Some(member) && is_static(node),
            // An interface's fields are always static.
            "constant_declaration" => declares(node, member, named),
            "field_declaration" => declares(node, member, named) && is_static(node),
            _ => false,
        };
    }
    Some(found)
}

/// Whether one of the declarators of a field is called `name`.
fn declares<'s>(field: Node, name: &str, named: impl Fn(Node) -> Option<&'s str>) -> bool {
    let mut c = field.walk();
    let found = field
        .children_by_field_name("declarator", &mut c)
        .any(|d| named(d) == Some(name));
    found
}

/// Whether a member is `static` and not `private`.
fn is_static(member: Node) -> bool {
    let modifiers = children(member)
        .into_iter()
        .filter(|c| c.kind() == "modifiers")
        .flat_map(children)
        .map(|m| m.kind())
        .collect::<Vec<_>>();
    modifiers.contains(&"static") && !modifiers.contains(&"private")
}

/// The source tree of the file at `path`: its directory without those of its
/// package, or the whole directory when that doesn't end in them.
fn source_root<'p>(path: &'p str, package: &str) -> &'p str {
    let dir = path.rsplit_once('/').map_or("", |(dir, _)| dir);
    if package.is_empty() {
        return dir;
    }
    match dir.strip_suffix(package.replace('.', "/").as_str()) {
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

/// The children of `n` without comments, anonymous nodes included.
fn children(n: Node) -> Vec<Node> {
    let mut c = n.walk();
    n.children(&mut c).filter(|n| !n.is_extra()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::{analyze, analyze_file, FileVersions};
    use std::path::Path;

    const OLD: &str = "package p;\n\npublic class K {\n    int a;\n}\n";
    const NEW: &str = "package q;\n\npublic class K {\n    int a;\n}\n";

    /// The moves found when one side changes `p/K.java` to `old` and adds
    /// `q/K.java` with the text `new`.
    fn moves(old: &str, new: &str) -> Vec<String> {
        let lang = crate::Language::from_path(Path::new("K.java")).unwrap();
        let found = [MergeSide::Ours, MergeSide::Theirs].map(|side| {
            let versions = |base, changed| match side {
                MergeSide::Ours => [base, changed, base, changed],
                MergeSide::Theirs => [base, base, changed, changed],
            };
            let files = [
                analyze(lang, Some("p/K.java"), versions(OLD, old)).unwrap(),
                analyze(lang, Some("q/K.java"), versions("", new)).unwrap(),
            ];
            let files: Vec<&FileAnalysis> = files.iter().collect();
            assert!(moved(&files, side.other()).is_empty());
            let all = moved(&files, side);
            let each = all.values().flatten();
            each.map(|m| format!("{}.{} -> {}", m.from, m.name, m.to))
                .collect::<Vec<_>>()
        });
        assert_eq!(found[0], found[1]);
        found[0].clone()
    }

    /// Without a move, the check reads no tree.
    #[test]
    fn other_changes_give_no_move() {
        assert_eq!(moves("", NEW), ["p.K -> q"]);
        let edited = OLD.replace("int a", "int b");
        let license = format!("// License.\n{OLD}");
        for (what, old, new) in [
            ("a body edit", edited.as_str(), ""),
            ("a deletion alone", "", ""),
            ("an added class alone", OLD, NEW),
            ("a changed license header", &license, ""),
            ("a move within the package", "", OLD),
            ("another class added", "", "package q;\n\nclass L {\n}\n"),
        ] {
            assert!(moves(old, new).is_empty(), "{what}");
        }
    }

    /// The findings when theirs changes `p/K.java` to `old` and `q/K.java` to
    /// `new`, and ours adds a file with `import`, and how many parses they took.
    fn check(old: &str, new: &str, import: &str) -> (usize, usize) {
        let user = format!("package r;\n\n{import}\n\npublic class B {{\n}}\n");
        let file = |path, base, ours, theirs, merged| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        };
        let versions = [
            file("p/K.java", OLD, OLD, old, old),
            file("q/K.java", "", "", new, new),
            file("r/B.java", "", &user, "", &user),
        ];
        // Without kept trees, every tree the check asks for is a parse.
        let files: Vec<_> = versions
            .iter()
            .map(|f| analyze_file(f, false).expect("parses"))
            .collect();
        let parses = || crate::parse::CACHED_PARSES.with(|n| n.get());
        let before = parses();
        let mut out = Vec::new();
        run(&files, &[], &mut out);
        (out.len(), parses() - before)
    }

    #[test]
    fn it_parses_nothing_unless_a_moved_class_is_imported() {
        let edited = OLD.replace("int a", "int b");
        for (what, old, new, import) in [
            ("a body edit", edited.as_str(), "", "import p.K;"),
            ("no import", "", NEW, ""),
            ("another import", "", NEW, "import java.util.List;"),
            ("the whole package", "", NEW, "import p.*;"),
        ] {
            assert_eq!(check(old, new, import), (0, 0), "{what}");
        }
        let (found, parses) = check("", NEW, "import p.K;");
        assert_eq!(found, 1);
        assert!(parses > 0, "the count above would miss a parse");
    }

    #[test]
    fn a_package_is_read_past_comments() {
        let lang = crate::Language::from_path(Path::new("K.java")).unwrap();
        for (src, want) in [
            ("package a.b;\nclass K {}\n", Some("a.b")),
            ("/* package x; */\n// y;\npackage a . b ;\n", Some("a.b")),
            ("package a./* c */b;\n", None),
            ("class K {}\n", Some("")),
        ] {
            let f = analyze(lang, Some("K.java"), [src; 4]).unwrap();
            assert_eq!(package_of(&f, BASE).as_deref(), want, "{src}");
        }
    }
}
