//! Go: `go test` discovery, package imports resolved through `go.mod`, and
//! same-package visibility (every file of a directory sees the others'
//! top-level names without an import).

use super::ecma::{join, normalize, parent};
use super::scan::{unquote, Import, ImportScan};
use super::{Framework, LangSupport, Repo};
use crate::parse::{named_children, parse_entities, text, Parsed};
use crate::{EntityKind, Language};
use tree_sitter::Node;

pub(super) struct Go;

impl LangSupport for Go {
    fn is_test(&self, path: &str) -> bool {
        path.ends_with("_test.go")
    }

    fn framework(&self, _path: &str, _repo: &Repo) -> Framework {
        Framework::GoTest
    }

    fn scan_imports(&self, root: Node, src: &str, out: &mut ImportScan) {
        for child in named_children(root) {
            match child.kind() {
                "package_clause" => {
                    out.package = named_children(child)
                        .into_iter()
                        .next()
                        .map(|n| text(n, src).to_string());
                }
                "import_declaration" => {
                    out.ranges.push(child.byte_range());
                    let mut stack = vec![child];
                    while let Some(node) = stack.pop() {
                        if node.kind() == "import_spec" {
                            import_spec(node, src, out);
                        } else {
                            stack.extend(named_children(node));
                        }
                    }
                }
                "function_declaration" => {
                    let name = child.child_by_field_name("name");
                    if name.is_some_and(|n| matches!(text(n, src), "init" | "TestMain")) {
                        out.load_at.push(child.start_byte());
                    }
                }
                "var_declaration" => var_loads(child, src, out),
                _ => {}
            }
        }
    }

    /// The non-test `.go` files of the package directory an import path
    /// names, found through the longest matching `go.mod` module path.
    /// Standard library and third-party packages resolve to nothing.
    fn resolve(&self, spec: &str, _from: &str, repo: &Repo) -> Vec<String> {
        let best = repo
            .go_modules()
            .iter()
            .filter(|(module, _)| {
                spec == module
                    || spec
                        .strip_prefix(module.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
            })
            .max_by_key(|(module, _)| module.len());
        let Some((module, dir)) = best else {
            return Vec::new();
        };
        let rest = spec[module.len()..].trim_start_matches('/');
        let Some(pkg_dir) = normalize(&join(dir, rest)) else {
            return Vec::new();
        };
        repo.files_in_dir(&pkg_dir)
            .filter(|f| f.ends_with(".go") && !self.is_test(f))
            .map(str::to_string)
            .collect()
    }

    /// Every use of a package-level name spells it (Go has no lookup of
    /// declarations by string). Known blind spots: `//go:linkname` and
    /// assembly (`.s`) references to a deleted name.
    fn textual_refs(&self) -> bool {
        true
    }

    /// Package `init` functions, `var _ = ...` declarations and
    /// `TestMain` run for every test of the package, though nothing names
    /// them.
    fn runs_unnamed(&self, name: &str) -> bool {
        matches!(name, "init" | "_" | "TestMain")
    }

    /// `_` is assigned to, never read.
    fn is_blank(&self, name: &str) -> bool {
        name == "_"
    }

    /// The other files of the same directory: non-test files for a non-test
    /// file, every file for a test file (tests see test helpers too).
    fn peers(&self, path: &str, repo: &Repo) -> Vec<String> {
        let is_test = self.is_test(path);
        repo.files_in_dir(parent(path))
            .filter(|f| *f != path && f.ends_with(".go") && (is_test || !self.is_test(f)))
            .map(str::to_string)
            .collect()
    }
}

/// Standard library packages whose `init` registers something in global
/// state other code reads (hash and image format registries, `expvar` and
/// `pprof` HTTP handlers, the embedded time zone database), plus cgo's `C`
/// and `unsafe`. Adding or removing one can change code that never names
/// it, so an import change of one widens to the whole file.
const GLOBAL_INIT: &[&str] = &[
    "C",
    "crypto",
    "embed",
    "expvar",
    "hash",
    "image",
    "net/http/pprof",
    "net/rpc",
    "plugin",
    "runtime",
    "time/tzdata",
    "unsafe",
];

/// For a Go file whose only top-level change is its imports: the top-level
/// symbols of `new` that mention a name bound by an added, removed or
/// changed import (bead yonk-69np). A symbol whose own text changed is
/// reported by the caller anyway. `None` (callers then treat the whole
/// file as changed) when either version doesn't scan, a changed import is
/// a dot or blank import, or its package is outside the standard library
/// or in [`GLOBAL_INIT`]: those can change code that never names them
/// through the package's `init`.
/// Each version comes with its parse, reused rather than parsed again
/// (bead yonk-io9j).
pub(super) fn import_users(old: (&str, &Parsed), new: (&str, &Parsed)) -> Option<Vec<String>> {
    let before = super::scan::scan_parsed(Language::Go, old.0, old.1)?;
    let after = super::scan::scan_parsed(Language::Go, new.0, new.1)?;
    // cgo: the C preamble is the comment above `import "C"`, part of the
    // import entity, and can change without any Go text changing.
    let cgo = |imports: &[Import]| {
        imports.iter().any(|i| match i {
            Import::Namespace { spec, .. }
            | Import::Star { spec }
            | Import::SideEffect { spec }
            | Import::Opaque { spec } => spec == "C",
            _ => false,
        })
    };
    if cgo(&before.imports) || cgo(&after.imports) {
        return None;
    }
    let mut names = Vec::new();
    let mut added = Vec::new();
    for import in symmetric_difference(&before.imports, &after.imports) {
        let Import::Namespace { local, spec } = import else {
            return None;
        };
        if !std_inert(spec) {
            return None;
        }
        let name = if local.is_empty() {
            std_package_name(spec).to_string()
        } else {
            local.clone()
        };
        if after.imports.contains(import) {
            added.push(name.clone());
        }
        names.push(name);
    }
    if names
        .iter()
        .any(|n| after.module_refs.binary_search(n).is_ok())
    {
        return None;
    }
    let users: Vec<String> = after
        .symbols
        .iter()
        .filter(|s| names.iter().any(|n| s.refs.binary_search(n).is_ok()))
        .map(|s| s.name.clone())
        .collect();
    // An added import nothing uses doesn't compile ("imported and not
    // used"), which fails every test of the package.
    let unused = added.iter().any(|n| {
        !after
            .symbols
            .iter()
            .any(|s| s.refs.binary_search(n).is_ok())
    });
    (!unused).then_some(users)
}

/// Top-level path elements of the standard library. A module path without
/// a dot (`module myapp`) is not enough: local modules can be dotless too.
const STD_ROOTS: &[&str] = &[
    "archive",
    "bufio",
    "bytes",
    "cmp",
    "compress",
    "container",
    "context",
    "database",
    "debug",
    "encoding",
    "errors",
    "flag",
    "fmt",
    "go",
    "html",
    "index",
    "io",
    "iter",
    "log",
    "maps",
    "math",
    "mime",
    "net",
    "os",
    "path",
    "reflect",
    "regexp",
    "slices",
    "sort",
    "strconv",
    "strings",
    "structs",
    "sync",
    "syscall",
    "testing",
    "text",
    "time",
    "unicode",
    "unique",
    "weak",
];

/// The imports in one list and not the other, counted as multisets.
fn symmetric_difference<'a>(a: &'a [Import], b: &'a [Import]) -> Vec<&'a Import> {
    let mut out = Vec::new();
    for (x, y) in [(a, b), (b, a)] {
        let mut used = vec![false; y.len()];
        for i in x {
            match y.iter().enumerate().position(|(j, o)| !used[j] && o == i) {
                Some(j) => used[j] = true,
                None => out.push(i),
            }
        }
    }
    out
}

/// A standard library import path (its first element in [`STD_ROOTS`])
/// outside [`GLOBAL_INIT`].
fn std_inert(spec: &str) -> bool {
    let first = spec.split('/').next().unwrap_or("");
    STD_ROOTS.contains(&first)
        && !GLOBAL_INIT.iter().any(|g| {
            spec == *g
                || spec
                    .strip_prefix(g)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
}

/// The name a standard library package is bound to without an alias: its
/// last path element, skipping a major version suffix (`math/rand/v2`).
pub(super) fn std_package_name(spec: &str) -> &str {
    let mut parts = spec.rsplit('/');
    let last = parts.next().unwrap_or(spec);
    let is_version =
        last.len() > 1 && last.starts_with('v') && last[1..].bytes().all(|b| b.is_ascii_digit());
    match parts.next() {
        Some(prev) if is_version => prev,
        _ => last,
    }
}

/// Record the specs of a top-level `var` declaration that loading the
/// package has to depend on (see [`ImportScan::load_at`]):
///
/// - `var X = f()` and `var _ = f()`: the call runs when the test binary
///   starts, so it can break a test that never names `X`.
/// - `var a, B = f(), g()`, and a group whose specs share a row: one symbol,
///   named `a`, so code that uses only `B` has no edge to it.
///
/// A variable whose initialiser calls nothing is left to the code that
/// names it.
fn var_loads(decl: Node, src: &str, out: &mut ImportScan) {
    let mut specs = Vec::new();
    let mut whole = false;
    for child in named_children(decl) {
        match child.kind() {
            "var_spec" => specs.push(child),
            "var_spec_list" => {
                let mut cursor = child.walk();
                for part in child.children(&mut cursor) {
                    // `parse/go.rs` splits a group only if each spec and
                    // the closing parenthesis start a line.
                    if matches!(part.kind(), "var_spec" | ")") {
                        whole |= !starts_line(src, part.start_byte());
                    }
                    if part.kind() == "var_spec" {
                        specs.push(part);
                    }
                }
            }
            _ => {}
        }
    }
    let whole = whole && specs.len() > 1;
    for spec in specs {
        let mut cursor = spec.walk();
        let names = spec.children_by_field_name("name", &mut cursor).count();
        let runs = || {
            spec.child_by_field_name("value")
                .is_some_and(|value| calls_code(value, src))
        };
        if whole || names > 1 || runs() {
            out.load_at.push(spec.start_byte());
        }
    }
}

/// Whether only blanks precede byte `at` on its line.
fn starts_line(src: &str, at: usize) -> bool {
    let before = src.get(..at).unwrap_or("");
    let line = before.rsplit('\n').next().unwrap_or("");
    line.bytes().all(|b| b == b' ' || b == b'\t')
}

/// Whether evaluating `value` may call a function of the repo. `new(T)`,
/// `make(T)` and the conversion `(*T)(nil)`, as in the usual interface
/// assertions, don't, and neither does a function literal that is only
/// stored: its body runs when something calls it.
fn calls_code(value: Node, src: &str) -> bool {
    let mut stack = vec![value];
    while let Some(node) = stack.pop() {
        if node.kind() == "func_literal" {
            continue;
        }
        if node.kind() == "call_expression" {
            let callee = node.child_by_field_name("function");
            let args = node.child_by_field_name("arguments");
            let inert = callee.is_some_and(|f| match f.kind() {
                "identifier" => matches!(text(f, src), "new" | "make"),
                "parenthesized_expression" => text(f, src)
                    .trim_start_matches(['(', ' '])
                    .starts_with('*')
                    && args.is_some_and(
                        |a| matches!(named_children(a).as_slice(), [arg] if arg.kind() == "nil"),
                    ),
                _ => false,
            });
            if !inert {
                return true;
            }
        }
        if node.kind() == "type_conversion_expression" && may_be_generic_call(node) {
            return true;
        }
        stack.extend(named_children(node));
    }
    false
}

/// Whether a conversion may really be a call: the grammar can't tell
/// `f[int](x)` from `T[int](x)`, nor `(*fs[i])(x)` from `(*T[int])(x)`, and
/// reads both as conversions. The assertion `(*T[int])(nil)` is no call.
fn may_be_generic_call(conversion: Node) -> bool {
    let operand = conversion.child_by_field_name("operand");
    let is_nil = operand.is_some_and(|o| o.kind() == "nil");
    let mut ty = conversion.child_by_field_name("type");
    while let Some(node) = ty {
        match node.kind() {
            "generic_type" => return true,
            "pointer_type" if is_nil => return false,
            "parenthesized_type" | "pointer_type" => {
                ty = named_children(node)
                    .into_iter()
                    .find(|n| n.kind() != "comment");
            }
            _ => return false,
        }
    }
    false
}

fn import_spec(node: Node, src: &str, out: &mut ImportScan) {
    let Some(path) = node.child_by_field_name("path") else {
        return;
    };
    let spec = unquote(text(path, src));
    match node.child_by_field_name("name") {
        Some(name) => match name.kind() {
            "dot" => out.imports.push(Import::Star { spec }),
            "blank_identifier" => out.imports.push(Import::SideEffect { spec }),
            _ => out.imports.push(Import::Namespace {
                local: text(name, src).to_string(),
                spec,
            }),
        },
        // Bound to the target package's own name.
        None => out.imports.push(Import::Namespace {
            local: String::new(),
            spec,
        }),
    }
}

/// The functions `go test` runs in one `_test.go` file (bead yonk-85m.12),
/// so `yonk verify` can pass them to `go test -run` instead of running the
/// whole package.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GoTestFuncs {
    /// Top-level `TestXxx`, `ExampleXxx` and `FuzzXxx` functions, in source
    /// order. `BenchmarkXxx` is left out: `go test` runs benchmarks only
    /// with `-bench`. `TestMain` is left out too; see [`Self::has_main`].
    pub names: Vec<String>,
    /// The file defines `TestMain`, which wraps every test of the package:
    /// callers should run the whole package.
    pub has_main: bool,
    /// The file may hold tests that no top-level function names: suite
    /// methods named `TestXxx` (testify, gocheck), run by a `TestXxx` that
    /// may live in another file, or a `var _ = ...` registration (Ginkgo's
    /// `var _ = Describe(...)`). Callers should run the whole package.
    pub indirect: bool,
}

/// The `go test` functions of a `_test.go` file's source, or `None` if it
/// doesn't parse (callers then run the whole package).
pub fn test_functions(src: &str) -> Option<GoTestFuncs> {
    let entities = parse_entities(Language::Go, src).ok()?;
    let mut out = GoTestFuncs::default();
    for e in &entities {
        let name = e.name.as_str();
        match e.kind {
            EntityKind::Function => {}
            // `Recv.TestXxx`: a suite test some other function runs.
            EntityKind::Method => {
                let method = name.rsplit('.').next().unwrap_or(name);
                out.indirect |= is_test_name(method, "Test");
                continue;
            }
            // `var _ = Describe(...)`, alone or in a group.
            EntityKind::Constant => {
                let src_text = src.get(e.span.clone()).unwrap_or("");
                out.indirect |= name == "_" || blank_var(src_text);
                continue;
            }
            _ => continue,
        }
        if name == "TestMain" {
            out.has_main = true;
        } else if ["Test", "Example", "Fuzz"]
            .iter()
            .any(|prefix| is_test_name(name, prefix))
        {
            out.names.push(name.to_string());
        }
    }
    Some(out)
}

/// Whether a top-level `var`/`const` declaration's text mentions the blank
/// identifier, as in `var _ = Describe(...)` or a `var ( _ = ... )` group.
/// Widens on doubt: any `_` token counts.
fn blank_var(decl: &str) -> bool {
    decl.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .any(|token| token == "_")
}

/// `go test`'s rule: `name` is `prefix` alone, or `prefix` followed by
/// anything but a lowercase letter (`TestFoo`, `Test_foo`, not `Testify`).
fn is_test_name(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix)
        .is_some_and(|rest| !rest.chars().next().is_some_and(char::is_lowercase))
}

#[cfg(test)]
mod test_function_tests {
    use super::*;

    #[test]
    fn tests_no_top_level_function_names_are_indirect() {
        // (source, indirect)
        let cases: &[(&str, bool)] = &[
            ("package a\nfunc (s *FooSuite) TestBar() {}\nfunc TestBaz(t *testing.T) {}\n", true),
            ("package a\nfunc (s *S) TestX(c *C) {}\n", true),
            ("package a\nvar _ = Describe(\"x\", func() {})\nfunc TestBaz(t *testing.T) {}\n", true),
            ("package a\nvar (\n\t_ = Describe(\"x\", func() {})\n\t_ = Describe(\"y\", func() {})\n)\n", true),
            ("package a\nvar (\n\tn = 1\n\t_ = Suite(&S{})\n)\n", true),
            ("package a\nfunc (s *S) helper() {}\nvar n = 1\nfunc TestBaz(t *testing.T) {}\n", false),
        ];
        for (src, indirect) in cases {
            let got = test_functions(src).unwrap_or_else(|| panic!("no parse: {src}"));
            assert_eq!(got.indirect, *indirect, "{src}");
        }
    }

    #[test]
    fn test_functions_table() {
        // (source, names, has_main); `None` names: doesn't parse.
        type Case<'a> = (&'a str, Option<&'a [&'a str]>, bool);
        let cases: &[Case] = &[
            (
                "package a\n\nimport \"testing\"\n\nfunc TestA1(t *testing.T) {}\nfunc TestA2(t *testing.T) {}\n",
                Some(&["TestA1", "TestA2"]),
                false,
            ),
            (
                "package a\nfunc Test(t *testing.T) {}\nfunc Test_x(t *testing.T) {}\nfunc Testify() {}\nfunc helper() {}\n",
                Some(&["Test", "Test_x"]),
                false,
            ),
            (
                "package a\nfunc BenchmarkB(b *testing.B) {}\nfunc ExampleE() {}\nfunc Example_suffix() {}\nfunc FuzzF(f *testing.F) {}\n",
                Some(&["ExampleE", "Example_suffix", "FuzzF"]),
                false,
            ),
            (
                "package a\nfunc TestMain(m *testing.M) {}\nfunc TestX(t *testing.T) {}\n",
                Some(&["TestX"]),
                true,
            ),
            (
                "package a\ntype S struct{}\nfunc (S) Helper() {}\nvar x = 1\n",
                Some(&[]),
                false,
            ),
            ("package a\nfunc TestBroken(t *testing.T) {\n", None, false),
        ];
        for (src, names, has_main) in cases {
            let got = test_functions(src);
            match names {
                None => assert_eq!(got, None, "{src}"),
                Some(names) => {
                    let got = got.unwrap_or_else(|| panic!("no parse: {src}"));
                    assert_eq!(got.names, *names, "{src}");
                    assert_eq!(got.has_main, *has_main, "{src}");
                    assert!(!got.indirect, "{src}");
                }
            }
        }
    }
}

#[cfg(test)]
mod package_var_tests {
    use crate::verify::{ChangedEntity, TestMap};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const P: &str = "p/p_test.go";
    const Q: &str = "q/q_test.go";

    /// A scratch directory, removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(files: &[(&str, &str)]) -> Scratch {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!("yonk-verify-go-var-{}-{n}", std::process::id());
            let dir = Scratch(std::env::temp_dir().join(name));
            for (path, text) in files {
                let path = dir.0.join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            dir
        }

        /// The tests a change to one entity selects.
        fn affected(&self, file: &str, entity: &str) -> Vec<String> {
            let map = TestMap::build(&self.0, None).unwrap();
            let sel = map.affected(&[ChangedEntity::entity(file, entity)]);
            assert!(sel.unmapped.is_empty(), "unmapped: {:?}", sel.unmapped);
            sel.tests.into_iter().map(|t| t.path).collect()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Package `p` with `var`, a package `q` that imports it, and an
    /// unrelated package. No test names the variable, `f` or `Unused`.
    fn repo(var: &str, extra: &[(&str, &str)]) -> Scratch {
        let p = format!(
            "package p\n\n{var}\n\nfunc f() int {{ return 1 }}\n\nfunc G() int {{ return 2 }}\n\nfunc Unused() int {{ return 3 }}\n"
        );
        let mut files = vec![
            ("go.mod", "module example.com/m\n\ngo 1.22\n"),
            ("p/p.go", p.as_str()),
            (
                P,
                "package p\n\nimport \"testing\"\n\nfunc TestG(t *testing.T) { G() }\n",
            ),
            (
                "q/q.go",
                "package q\n\nimport \"example.com/m/p\"\n\nfunc H() int { return p.G() }\n",
            ),
            (
                Q,
                "package q\n\nimport \"testing\"\n\nfunc TestH(t *testing.T) { H() }\n",
            ),
            (
                "other/o_test.go",
                "package other\n\nimport \"testing\"\n\nfunc TestO(t *testing.T) {}\n",
            ),
        ];
        files.extend_from_slice(extra);
        Scratch::new(&files)
    }

    #[test]
    fn a_call_in_an_initialiser_runs_in_every_test_that_loads_the_package() {
        // (declaration, changed entity, expected tests)
        let cases: &[(&str, &str, &[&str])] = &[
            ("var X = f()", "f", &[P, Q]),
            ("var (\n\ta = 0\n\tX = f()\n)", "f", &[P, Q]),
            ("var X = f()", "X", &[P, Q]),
            ("var X = func() int { return f() }()", "f", &[P, Q]),
            // Nothing runs at start, or the changed code is not what runs.
            ("var X = 1", "f", &[]),
            ("var X = 1", "X", &[]),
            ("var X = func() int { return f() }", "f", &[]),
            ("var X = f()", "Unused", &[]),
        ];
        for (var, changed, want) in cases {
            let got = repo(var, &[]).affected("p/p.go", changed);
            assert_eq!(got, *want, "{var}: {changed} changed");
        }
    }

    #[test]
    fn a_variable_is_still_selected_by_the_test_that_names_it() {
        let names_x = (
            "p/x_test.go",
            "package p\n\nimport \"testing\"\n\nfunc TestX(t *testing.T) { _ = X }\n",
        );
        let repo = repo("var X = 1", &[names_x]);
        assert_eq!(repo.affected("p/p.go", "X"), ["p/x_test.go"]);
    }

    #[test]
    fn a_registration_reaches_the_tests_that_import_the_plugin() {
        let repo = Scratch::new(&[
            ("go.mod", "module example.com/m\n\ngo 1.22\n"),
            (
                "registry/registry.go",
                "package registry\n\nvar fns = map[string]func() string{}\n\nfunc Register(name string, f func() string) bool { fns[name] = f; return true }\n\nfunc Get(name string) func() string { return fns[name] }\n",
            ),
            (
                "plugins/plugins.go",
                "package plugins\n\nimport \"example.com/m/registry\"\n\nfunc Hello() string {\n\treturn \"hi\"\n}\n\nfunc Bye() string {\n\treturn \"bye\"\n}\n\nvar Registered = registry.Register(\"hello\", Hello)\n",
            ),
            (
                "app/app_test.go",
                "package app\n\nimport (\n\t\"testing\"\n\n\t_ \"example.com/m/plugins\"\n\t\"example.com/m/registry\"\n)\n\nfunc TestHello(t *testing.T) {\n\tif registry.Get(\"hello\")() != \"hi\" {\n\t\tt.Fatal(\"hello\")\n\t}\n}\n",
            ),
        ]);
        let file = "plugins/plugins.go";
        assert_eq!(repo.affected(file, "Hello"), ["app/app_test.go"]);
        assert!(repo.affected(file, "Bye").is_empty());
    }
}
