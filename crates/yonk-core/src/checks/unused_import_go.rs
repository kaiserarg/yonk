//! Part of check 1, [`FindingKind::BrokenReference`]: each side of a merge
//! removes one of the last uses of a Go import. Both versions still use it, so
//! both keep it, but nothing in the merge does, and Go refuses to compile an
//! unused import (bead yonk-61u34).
//!
//! # What counts
//!
//! The import must be the only one of its name, with the same alias and path
//! in all four versions. A use is `name.X`, in an expression or a type. Base
//! and both sides must have one that is certainly of the import, each side
//! fewer than base, and the merge none. The sides must explain every lost use:
//! when a resolution by hand removed more, nothing is reported.
//!
//! Without an alias, the name is the last element of the path when that can be
//! a package name; `go-yaml`, `yaml.v3` and `/v2` are left out. The package may
//! still be named otherwise (`x/client` may be `xclient`), so `client.X` only
//! proves the name when nothing nearer can be `client`: no other identifier of
//! the same declaration, and nothing the package declares.
//!
//! Only files of the merge are seen, so that `client` may also be a variable of
//! an unchanged file, and the import still used by its real name. Unless the
//! path makes the name [`certain`], nothing is reported when the merge has a
//! qualifier it does not explain ([`may_have_another_name`]), or when a file
//! that can't be analyzed mentions the name.
//!
//! Files the `go` command ignores ([`ignored`]) are left out: nothing compiles
//! them with the package.
//!
//! Known limit: a local counts as an explanation in the whole file, so an
//! import whose real name is also a local's (`xclient := xclient.New()`) can
//! still be taken for unused when `client` is such a variable.
//!
//! # Cost
//!
//! A text scan ([`dropped`]) of the Go files both sides changed. Trees are only
//! read for an import that each side seems to use less.

use super::{
    go_dir, mentions, walk, FileAnalysis, Finding, FindingKind, BASE, MERGED, OURS, THEIRS,
};
use crate::Language;
use std::collections::HashMap;
use tree_sitter::Node;

/// The standard library's packages with a path of one element. Any other such
/// path is a local module, whose package may have another name.
const STD_TOP: &[&str] = &[
    "bufio", "bytes", "cmp", "context", "crypto", "embed", "encoding", "errors", "expvar", "flag",
    "fmt", "hash", "html", "image", "io", "iter", "log", "maps", "math", "mime", "net", "os",
    "path", "plugin", "reflect", "regexp", "runtime", "slices", "sort", "strconv", "strings",
    "structs", "sync", "syscall", "testing", "time", "unicode", "unique", "unsafe", "weak",
];

/// The standard library's directories with packages in them. A package there is
/// always called like the last element of its path.
const STD_PARENTS: &[&str] = &[
    "archive",
    "compress",
    "container",
    "crypto",
    "database",
    "debug",
    "encoding",
    "go",
    "hash",
    "html",
    "image",
    "index",
    "io",
    "log",
    "math",
    "mime",
    "net",
    "os",
    "path",
    "regexp",
    "runtime",
    "sync",
    "testing",
    "text",
    "time",
    "unicode",
];

/// The alias and the path of an import.
type Import<'a> = (Option<&'a str>, &'a str);

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    for f in files {
        let Some(path) = f.path.filter(|_| f.lang == Language::Go) else {
            continue;
        };
        if ignored(path) || !both_changed(&f.src) {
            continue;
        }
        for name in dropped(&f.import_texts(MERGED), &f.src) {
            let Some((alias, import)) = left_unused(f, name) else {
                continue;
            };
            if package_declares(files, go_dir(path), name) {
                continue;
            }
            if !certain(alias, import)
                && (opaque.iter().any(|text| mentions(text, name)) || may_have_another_name(f))
            {
                continue;
            }
            out.push(Finding {
                path: Some(path.to_string()),
                kind: FindingKind::BrokenReference,
                symbol: name.to_string(),
                side: None,
                message: format!(
                    "each side removed a use of `{name}`; nothing uses the import any more, \
                     and Go refuses to compile it"
                ),
            });
        }
    }
}

/// Whether the `go` command skips the file at `path`: its name or a directory's
/// starts with `_` or `.`, or a directory is called `testdata`.
fn ignored(path: &str) -> bool {
    let hidden = |part: &str| part.starts_with(['_', '.']) && !matches!(part, "." | "..");
    let (dirs, file) = path.rsplit_once('/').unwrap_or(("", path));
    hidden(file) || dirs.split('/').any(|dir| dir == "testdata" || hidden(dir))
}

// ------------------------------------------------------------- Text gate

/// Whether the merge is neither side's own text and both sides changed base.
fn both_changed(src: &[&str; 4]) -> bool {
    [OURS, THEIRS]
        .iter()
        .all(|&side| src[side] != src[BASE] && src[side] != src[MERGED])
}

/// The names the import statements `imports` seem to bind of which each side
/// has fewer uses than base, and the merge fewer than each side. Reads text
/// only, so [`left_unused`] must confirm them.
fn dropped<'a>(imports: &[&'a str], src: &[&str; 4]) -> Vec<&'a str> {
    let mut names: Vec<&str> = imports
        .iter()
        .flat_map(|text| text.lines())
        .filter_map(line_name)
        .collect();
    names.sort_unstable();
    names.dedup();
    names.retain(|name| {
        let [base, ours, theirs, merged] = src.map(|s| dotted(s, name));
        merged < ours.min(theirs) && ours.max(theirs) < base
    });
    names
}

/// The name the import on `line` binds, if there is one.
fn line_name(line: &str) -> Option<&str> {
    let (before, rest) = line.split_once(['"', '`'])?;
    let (path, _) = rest.split_once(['"', '`'])?;
    let alias = before
        .rsplit(|c: char| c.is_whitespace() || c == '(')
        .find(|word| !word.is_empty())
        .filter(|word| *word != "import");
    bound_name(alias, path)
}

/// The name an import binds; `None` when it binds none (`_`, `.`, `"C"`) or
/// the path does not tell the package's name.
fn bound_name<'a>(alias: Option<&'a str>, path: &'a str) -> Option<&'a str> {
    if path == "C" {
        return None;
    }
    if let Some(alias) = alias {
        return (!matches!(alias, "_" | ".")).then_some(alias);
    }
    let name = path.rsplit('/').next()?;
    let version = name
        .strip_prefix('v')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    let identifier = name.starts_with(|c: char| c.is_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_alphanumeric() || c == '_');
    (identifier && !version).then_some(name)
}

/// How often `text` has the word `name` with a dot after it, outside lines that
/// are only a `//` comment, so that commenting a use out drops it. Other
/// comments and strings still count, which can only hide a finding.
fn dotted(text: &str, name: &str) -> usize {
    text.lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .map(|line| {
            line.match_indices(name)
                .filter(|&(i, _)| {
                    let before = line[..i].chars().next_back();
                    line[i + name.len()..].starts_with('.')
                        && !before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.')
                })
                .count()
        })
        .sum()
}

// ----------------------------------------------------------------- Trees

/// The import `name` when the merge has no use of it left, while base and both
/// sides have one, and the sides together removed at least as many as base has.
fn left_unused<'a>(f: &FileAnalysis<'a>, name: &str) -> Option<Import<'a>> {
    if !(0..4).all(|v| f.tree_ok(v)) {
        return None;
    }
    // The merge first: most candidates still have a use there.
    let merged = Uses::read(f, MERGED, name).filter(|m| m.spelled == 0)?;
    let same = |v| Uses::read(f, v, name).filter(|u| u.import == merged.import && u.proven > 0);
    let base = same(BASE)?.all;
    let ours = same(OURS)?.all;
    let theirs = same(THEIRS)?.all;
    // Both keep one, so this also means that each has fewer than base.
    (ours + theirs <= base).then_some(merged.import)
}

/// Whether an import surely binds the name [`bound_name`] tells: it has an
/// alias, or is of the standard library ([`STD_TOP`], [`STD_PARENTS`]).
fn certain(alias: Option<&str>, path: &str) -> bool {
    alias.is_some()
        || match path.split_once('/') {
            Some((root, _)) => STD_PARENTS.contains(&root),
            None => STD_TOP.contains(&path),
        }
}

/// Whether the merge has a qualifier `y` (`y.Exported`) that may be an import's
/// real name: no import seems to bind it, and it is never declared or used
/// without a selector. True when the file can't be read.
fn may_have_another_name(f: &FileAnalysis) -> bool {
    let (Some(tree), Some(imported)) = (f.tree(MERGED), f.imported(MERGED)) else {
        return true;
    };
    let src = f.src[MERGED];
    // Per operand: its selectors, and whether one has an exported name.
    let mut operands: HashMap<&str, (usize, bool)> = HashMap::new();
    let mut unknown = false;
    walk(&tree, |node| match node.kind() {
        "selector_expression" => {
            let operand = node
                .child_by_field_name("operand")
                .filter(|o| o.kind() == "identifier");
            if let Some(operand) = operand {
                let Some(name) = src.get(operand.byte_range()) else {
                    unknown = true;
                    return;
                };
                let (count, qualifies) = operands.entry(name).or_default();
                *count += 1;
                *qualifies |= exported(node, "field", src);
            }
        }
        // Only a package can qualify a type.
        "qualified_type" => {
            unknown |= !node
                .child_by_field_name("package")
                .and_then(|p| src.get(p.byte_range()))
                .is_some_and(|p| imported.contains(p));
        }
        _ => {}
    });
    unknown
        || operands.into_iter().any(|(name, (count, qualifies))| {
            qualifies
                && !imported.contains(name)
                && !f.bare_refs(MERGED, name).is_some_and(|all| all > count)
        })
}

/// How one version of a file imports and uses a name.
struct Uses<'a> {
    /// Its only import.
    import: Import<'a>,
    /// Every `name.X`.
    all: usize,
    /// Every node spelled `name` that could be a use, those of `all` too.
    spelled: usize,
    /// Those of `all` that can't be of a local or a parameter called `name`.
    proven: usize,
}

impl<'a> Uses<'a> {
    /// `None` when the version can't be read, or when not exactly one import
    /// binds `name`.
    fn read(f: &FileAnalysis<'a>, v: usize, name: &str) -> Option<Self> {
        let tree = f.tree(v)?;
        let src = f.src[v];
        let mut top = children(tree.root_node()).into_iter().peekable();
        let mut imports = Vec::new();
        let (mut all, mut spelled, mut proven) = (0, 0, 0);
        let mut decl = Decl::default();
        walk(&tree, |node| {
            if top.next_if(|t| t.id() == node.id()).is_some() {
                proven += std::mem::take(&mut decl).proven();
            }
            match node.kind() {
                "import_spec" => imports.push(import(node, src)),
                "selector_expression" => {
                    let operand = node
                        .child_by_field_name("operand")
                        .filter(|o| o.kind() == "identifier" && is(*o, src, name));
                    if operand.is_some() {
                        all += 1;
                        decl.selectors += 1;
                        decl.exported += usize::from(exported(node, "field", src));
                    }
                }
                "qualified_type" => {
                    let package = node.child_by_field_name("package");
                    if package.is_some_and(|p| is(p, src, name)) {
                        all += 1;
                        decl.exported += usize::from(exported(node, "name", src));
                    }
                }
                "identifier" | "type_identifier" if is(node, src, name) => {
                    spelled += 1;
                    decl.identifiers += 1;
                }
                "package_identifier" if is(node, src, name) => {
                    let named = |p: Node| matches!(p.kind(), "import_spec" | "package_clause");
                    spelled += usize::from(!node.parent().is_some_and(named));
                }
                _ => {}
            }
        });
        proven += decl.proven();
        let mut only = None;
        for import in imports {
            let (alias, path) = import?;
            match bound_name(alias, path) {
                Some(bound) if bound == name => {
                    if only.replace((alias, path)).is_some() {
                        return None;
                    }
                }
                // Its package may well be called `name`: `x/name/v2`.
                None if alias.is_none() && path.contains(name) => return None,
                _ => {}
            }
        }
        Some(Uses {
            import: only?,
            all,
            spelled,
            proven,
        })
    }
}

/// What one top-level declaration does with the name.
#[derive(Default)]
struct Decl {
    /// Identifiers spelled like it, those of `selectors` too.
    identifiers: usize,
    /// Expressions `name.x`.
    selectors: usize,
    /// Expressions and types `name.X`: an import only has exported names.
    exported: usize,
}

impl Decl {
    /// The uses certainly not of something the declaration itself calls so.
    fn proven(self) -> usize {
        if self.identifiers == self.selectors {
            self.exported
        } else {
            0
        }
    }
}

/// The alias and the path of an `import_spec`.
fn import<'a>(spec: Node, src: &'a str) -> Option<Import<'a>> {
    let alias = match spec.child_by_field_name("name") {
        Some(alias) => Some(src.get(alias.byte_range())?),
        None => None,
    };
    let path = src.get(spec.child_by_field_name("path")?.byte_range())?;
    Some((alias, path.trim_matches(['"', '`'])))
}

/// Whether the name in `field` of `node` starts with an uppercase letter.
fn exported(node: Node, field: &str, src: &str) -> bool {
    node.child_by_field_name(field)
        .and_then(|n| src.get(n.byte_range()))
        .is_some_and(|text| text.starts_with(char::is_uppercase))
}

fn is(node: Node, src: &str, name: &str) -> bool {
    src.get(node.byte_range()) == Some(name)
}

/// Whether a Go file of the merge in `dir` declares `name` at package level in
/// any version, or can't be read.
fn package_declares(files: &[FileAnalysis], dir: &str, name: &str) -> bool {
    files
        .iter()
        .filter(|f| f.lang == Language::Go && f.path.map(go_dir) == Some(dir))
        .any(|f| {
            (0..4).any(|v| !f.tree_ok(v) || f.defs[v].contains_key(name) || declares(f, v, name))
        })
}

/// Whether version `v` has a package-level variable, constant or type `name`.
/// The entities only have the first name of `var a, b = f()` and of a group on
/// one line, like `type (a int; b string)`.
fn declares(f: &FileAnalysis, v: usize, name: &str) -> bool {
    let Some(tree) = f.tree(v) else {
        return true; // Unknown, so possibly.
    };
    let mut nodes = children(tree.root_node());
    while let Some(node) = nodes.pop() {
        match node.kind() {
            "var_declaration" | "const_declaration" | "var_spec_list" | "type_declaration" => {
                nodes.extend(children(node));
            }
            "var_spec" | "const_spec" | "type_spec" | "type_alias" => {
                let mut cursor = node.walk();
                let mut names = node.children_by_field_name("name", &mut cursor);
                if names.any(|n| is(n, f.src[v], name)) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMPORTS: &str = "import (\n\t\"fmt\"\n\tj \"encoding/json\"\n)";
    const TWO: &str = "fmt.Print(1)\nj.Marshal(2)\nfmt.Print(3)\n";

    /// [`dropped`] takes no [`FileAnalysis`], so it can't parse or walk.
    #[test]
    fn the_text_gate_stops_unless_each_side_dropped_a_use() {
        let one = "j.Marshal(2)\nfmt.Print(3)\n";
        let other = "fmt.Print(1)\nj.Marshal(2)\n";
        let none = "j.Marshal(2)\n";
        let more = "fmt.Print(1)\nj.Marshal(2)\nfmt.Print(3)\nfmt.Print(4)\n";
        let cases: [(&str, [&str; 4], &[&str]); 6] = [
            ("each side", [TWO, one, other, none], &["fmt"]),
            ("no side", [TWO, TWO, TWO, TWO], &[]),
            ("ours only", [TWO, one, TWO, one], &[]),
            ("theirs only", [TWO, TWO, one, one], &[]),
            ("the same use", [TWO, one, one, one], &[]),
            ("one side adds", [TWO, one, more, other], &[]),
        ];
        for (case, src, want) in cases {
            assert_eq!(dropped(&[IMPORTS], &src), want, "{case}");
        }
    }

    #[test]
    fn a_file_only_one_side_changed_is_not_scanned() {
        assert!(both_changed(&["a", "b", "c", "d"]));
        for src in [
            ["a", "a", "b", "b"],
            ["a", "b", "a", "b"],
            ["a", "b", "b", "b"],
            ["a", "b", "c", "b"],
        ] {
            assert!(!both_changed(&src), "{src:?}");
        }
    }

    #[test]
    fn paths_the_go_command_skips_are_ignored() {
        for path in [
            "a/testdata/a.go",
            "_old/a.go",
            "a/.x/a.go",
            "a/_a.go",
            ".a.go",
        ] {
            assert!(ignored(path), "{path}");
        }
        for path in [
            "a.go",
            "a/a_test.go",
            "./a/a.go",
            "vendor/x/a.go",
            "a/testdata.go",
        ] {
            assert!(!ignored(path), "{path}");
        }
    }

    #[test]
    fn import_lines_bind_these_names() {
        let cases = [
            ("import \"fmt\"", Some("fmt")),
            ("import(\"fmt\")", Some("fmt")),
            ("import `net/http`", Some("http")),
            ("import (f \"fmt\"", Some("f")),
            ("\tyaml \"gopkg.in/yaml.v3\" // YAML", Some("yaml")),
            ("\t\"k8s.io/api/vet\"", Some("vet")),
            ("\t\"k8s.io/api/core/v1\"", None),
            ("\t\"gopkg.in/yaml.v3\"", None),
            ("\t\"github.com/x/go-yaml\"", None),
            ("\t_ \"embed\"", None),
            ("\t. \"math\"", None),
            ("import \"C\"", None),
            ("import (", None),
            ("\t\"", None),
        ];
        for (line, want) in cases {
            assert_eq!(line_name(line), want, "{line}");
        }
    }

    #[test]
    fn an_alias_or_a_standard_library_path_makes_the_name_certain() {
        for path in [
            "fmt",
            "strings",
            "os",
            "net/http",
            "encoding/json",
            "go/ast",
        ] {
            assert!(certain(None, path), "{path}");
        }
        for path in ["client", "x/client", "github.com/x/client", "network/http"] {
            assert!(!certain(None, path), "{path}");
            assert!(certain(Some("client"), path), "{path}");
        }
    }

    #[test]
    fn only_whole_words_before_a_dot_are_uses() {
        let text = "fmt.A xfmt.A _fmt.A x.fmt.A éfmt.A fmt fmtx.A (fmt.B)";
        assert_eq!(dotted(text, "fmt"), 2);
        assert_eq!(dotted("é.A", "é"), 1);
    }

    #[test]
    fn a_line_that_is_a_comment_has_no_uses() {
        assert_eq!(dotted("// fmt.A\n\t// fmt.B\nfmt.C // fmt.D", "fmt"), 2);
    }
}
