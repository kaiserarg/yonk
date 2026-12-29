//! `TestMap::affected` never misses a test in a generated Java repo: a test
//! whose calls lead to the changed method is always selected. The oracle is
//! the generated graph of calls between methods; nothing is compiled or run.
//! Extra tests are allowed, except where nothing connects them to the change
//! (`SoloTest`, and every test when all links are plain imports).
//!
//! Deletions drop one method and keep its class: when a top-level class goes
//! and its file stays, the map misses the users in its own package (a blind
//! spot listed in `verify/langpacks.rs`).
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use proptest::{
    prelude::*,
    sample::Index,
    test_runner::{Config, RngSeed, TestCaseError, TestRunner},
};
use yonk_core::verify::{diff_entities, ChangedEntity, Framework, Selection, TestFile, TestMap};

fn config() -> Config {
    let env = Config::default();
    Config {
        cases: env.cases.max(256),
        rng_seed: match env.rng_seed {
            RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
            fixed => fixed,
        },
        failure_persistence: None,
        ..env
    }
}

/// Path -> text.
type Tree = BTreeMap<String, String>;

/// A scratch directory, removed on drop.
struct Dir(PathBuf);

impl Dir {
    /// Write `files` in the order given.
    fn new<'a>(files: impl IntoIterator<Item = (&'a String, &'a String)>) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("yonk-prop-affected-java-{}-{n}", std::process::id());
        let dir = Dir(std::env::temp_dir().join(name));
        for (path, text) in files {
            dir.write(path, text);
        }
        dir
    }

    fn write(&self, path: &str, text: impl AsRef<[u8]>) {
        let full = self.join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, text).unwrap();
    }

    fn map(&self) -> TestMap {
        TestMap::build(self, None).unwrap()
    }
}

impl Deref for Dir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// How often each interesting case came up, so no test passes vacuously.
#[derive(Default)]
struct Counts(RefCell<BTreeMap<String, usize>>);

impl Counts {
    fn hit(&self, name: impl Into<String>) {
        *self.0.borrow_mut().entry(name.into()).or_default() += 1;
    }

    fn at_least<S: AsRef<str>>(&self, floor: usize, names: impl IntoIterator<Item = S>) {
        let counts = self.0.borrow();
        for name in names {
            let name = name.as_ref();
            let n = counts.get(name).copied().unwrap_or(0);
            assert!(n >= floor, "{name}: {n} < {floor} in {counts:#?}");
        }
    }
}

/// How a call reaches method `m` of class `C`, or of `C.N`, in package `p`.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Form {
    /// `import p.C; C.m()`
    Import,
    /// `C.m()`, in the package of `C`.
    SamePackage,
    /// `import p.*; C.m()`
    PackageStar,
    /// `import p.C.N; N.m()`
    ImportNested,
    /// `import p.C.*; N.m()`
    NestedStar,
    /// `import static p.C.m; m()`
    StaticImport,
    /// `import static p.C.*; m()`
    StaticStar,
    /// `p.C.m()[0]`
    Qualified,
    /// `p.C.m().length`
    QualifiedField,
    /// `m()`, in a class that extends `C`, at any distance.
    Inherited,
    /// `import q.D; D.m()`, where `D` extends `C`, at any distance.
    Subclass,
}
const FORMS: [Form; 11] = [
    Form::Import,
    Form::SamePackage,
    Form::PackageStar,
    Form::ImportNested,
    Form::NestedStar,
    Form::StaticImport,
    Form::StaticStar,
    Form::Qualified,
    Form::QualifiedField,
    Form::Inherited,
    Form::Subclass,
];
/// The shapes for which the selection is exact.
const PLAIN: [Form; 3] = [Form::Import, Form::StaticImport, Form::SamePackage];

const PACKAGES: [&str; 3] = ["com.acme.a", "com.acme.a.b", "com.Acme.c"];

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Class,
    Enum,
    Record,
    Interface,
}

#[derive(Debug, Clone)]
struct Link {
    callee: Index,
    form: Form,
    /// The class `D` of [`Form::Subclass`].
    via: Index,
}

#[derive(Debug, Clone)]
struct Class {
    package: Index,
    kind: Kind,
    /// An earlier class to extend, if both are classes.
    parent: Option<Index>,
    /// `extends p.C`, not `import p.C;`.
    qualified: bool,
}

#[derive(Debug, Clone)]
struct Method {
    class: Index,
    /// In `static class N` inside the class.
    nested: bool,
    calls: Vec<Link>,
}

#[derive(Debug, Clone)]
struct Test {
    package: Index,
    /// `T0Spec`, a test only by its `@Test`, not `T0Test`.
    spec: bool,
    /// The calls are in a class `H0` next to the test, which calls that.
    helper: bool,
    calls: Vec<Link>,
}

/// What proptest generates and shrinks.
#[derive(Debug, Clone)]
struct Plan {
    packages: usize,
    classes: Vec<Class>,
    methods: Vec<Method>,
    tests: Vec<Test>,
}

fn plan() -> impl Strategy<Value = Plan> {
    let link = || {
        let form = prop::sample::select(&FORMS[..]);
        (any::<Index>(), form, any::<Index>()).prop_map(|(callee, form, via)| Link {
            callee,
            form,
            via,
        })
    };
    let kind = prop_oneof![
        6 => Just(Kind::Class),
        1 => Just(Kind::Enum),
        1 => Just(Kind::Record),
        1 => Just(Kind::Interface),
    ];
    let class = (
        any::<Index>(),
        kind,
        prop::option::of(any::<Index>()),
        any::<bool>(),
    )
        .prop_map(|(package, kind, parent, qualified)| Class {
            package,
            kind,
            parent,
            qualified,
        });
    let method = (
        any::<Index>(),
        prop::bool::weighted(0.3),
        prop::collection::vec(link(), 0..3),
    )
        .prop_map(|(class, nested, calls)| Method {
            class,
            nested,
            calls,
        });
    let test = (
        any::<Index>(),
        any::<bool>(),
        prop::bool::weighted(0.3),
        prop::collection::vec(link(), 1..3),
    )
        .prop_map(|(package, spec, helper, calls)| Test {
            package,
            spec,
            helper,
            calls,
        });
    (
        1..=PACKAGES.len(),
        prop::collection::vec(class, 3..=8),
        prop::collection::vec(method, 4..14),
        prop::collection::vec(test, 2..=4),
    )
        .prop_map(|(packages, classes, methods, tests)| Plan {
            packages,
            classes,
            methods,
            tests,
        })
}

/// A plan with only [`PLAIN`] links and no inheritance, nesting or helpers.
fn plain_plan() -> impl Strategy<Value = Plan> {
    let forms = prop::collection::vec(prop::sample::select(&PLAIN[..]), 40);
    (plan(), forms).prop_map(|(mut plan, forms)| {
        for class in &mut plan.classes {
            class.parent = None;
        }
        for method in &mut plan.methods {
            method.nested = false;
        }
        for test in &mut plan.tests {
            test.helper = false;
        }
        let methods = plan.methods.iter_mut().flat_map(|m| &mut m.calls);
        let tests = plan.tests.iter_mut().flat_map(|t| &mut t.calls);
        for (link, form) in methods.chain(tests).zip(forms.iter().cycle()) {
            link.form = *form;
        }
        plan
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Caller {
    Method(usize),
    Test(usize),
}

/// One call. `form` is `None` inside a class.
#[derive(Debug, Clone)]
struct Edge {
    from: Caller,
    to: usize,
    form: Option<Form>,
}

/// How to render one method.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Change {
    None,
    Edit,
    /// Only the method goes; its class, callers and imports stay.
    Delete,
}

/// The file a call is written in.
struct Site {
    from: Caller,
    package: &'static str,
    /// `None` in a test or its helper.
    class: Option<usize>,
    /// Its methods number below this.
    limit: usize,
}

/// What the calls of a file need at its top.
#[derive(Default)]
struct Scope {
    imports: BTreeSet<String>,
    /// The class it extends.
    parent: Option<usize>,
}

#[derive(Debug)]
struct Generated {
    plan: Plan,
    /// Per class: its package, file and superclass.
    packages: Vec<&'static str>,
    files: Vec<String>,
    parents: Vec<Option<usize>>,
    /// Per method: its class.
    home: Vec<usize>,
    /// Per test: its package and file.
    test_packages: Vec<&'static str>,
    tests: Vec<String>,
    edges: Vec<Edge>,
}

/// The pair nothing else is connected to.
const SOLO: &str = "src/main/java/org/solo/Solo.java";
const SOLO_TEST: &str = "src/test/java/org/solo/SoloTest.java";

impl Generated {
    fn new(plan: Plan) -> Self {
        let package = |i: &Index| PACKAGES[i.index(plan.packages)];
        let packages: Vec<_> = plan.classes.iter().map(|c| package(&c.package)).collect();
        let files = packages
            .iter()
            .enumerate()
            .map(|(c, p)| java("main", p, &format!("C{c}")))
            .collect();
        let is_class = |c: usize| plan.classes[c].kind == Kind::Class;
        let parents = plan
            .classes
            .iter()
            .enumerate()
            .map(|(c, class)| {
                let parent = class.parent.filter(|_| c > 0)?.index(c);
                (is_class(c) && is_class(parent)).then_some(parent)
            })
            .collect();
        let home = plan
            .methods
            .iter()
            .map(|m| m.class.index(plan.classes.len()))
            .collect();
        let test_packages: Vec<_> = plan.tests.iter().map(|t| package(&t.package)).collect();
        let tests = (0..plan.tests.len())
            .map(|i| java("test", test_packages[i], &test_name(&plan, i)))
            .collect();
        let mut repo = Generated {
            plan,
            packages,
            files,
            parents,
            home,
            test_packages,
            tests,
            edges: Vec::new(),
        };
        repo.edges = repo.render(0, Change::None).1;
        repo
    }

    fn path(&self, method: usize) -> &str {
        &self.files[self.home[method]]
    }

    /// `m0`, or `N1.m0` for a nested class's method.
    fn member(&self, method: usize) -> String {
        match self.plan.methods[method].nested {
            true => format!("N{}.m{method}", self.home[method]),
            false => format!("m{method}"),
        }
    }

    /// The name the map knows `method` by.
    fn entity(&self, method: usize) -> String {
        format!("C{}.{}", self.home[method], self.member(method))
    }

    fn full_name(&self, class: usize) -> String {
        format!("{}.C{class}", self.packages[class])
    }

    /// Whether `class` is `ancestor` or extends it, at any distance.
    fn is_a(&self, class: usize, ancestor: usize) -> bool {
        let up = |c: &usize| self.parents[*c];
        std::iter::successors(Some(class), up).any(|c| c == ancestor)
    }

    /// The classes, other than the caller's, that inherit from `class`.
    fn subclasses(&self, class: usize, site: &Site) -> Vec<usize> {
        (0..self.files.len())
            .filter(|&c| c != class && Some(c) != site.class && self.is_a(c, class))
            .collect()
    }

    /// Write one call, adding what it needs to `scope`.
    fn call(&self, site: &Site, link: &Link, scope: &mut Scope, edges: &mut Vec<Edge>) -> String {
        let to = link.callee.index(site.limit);
        let class = self.home[to];
        let member = self.member(to);
        let nested = self.plan.methods[to].nested;
        let mut edge = |form| {
            edges.push(Edge {
                from: site.from,
                to,
                form,
            });
        };
        if site.class == Some(class) {
            edge(None);
            return format!("{member}()[0]");
        }
        let form = match link.form {
            Form::SamePackage if site.package != self.packages[class] => Form::Import,
            Form::ImportNested | Form::NestedStar if !nested => Form::Import,
            Form::Inherited => {
                let is_class = self.plan.classes[class].kind == Kind::Class;
                if site.class.is_none() && scope.parent.is_none() && is_class {
                    scope.parent = Some(class);
                }
                match scope.parent {
                    Some(parent) if self.is_a(parent, class) => Form::Inherited,
                    _ => Form::Import,
                }
            }
            Form::Subclass if self.subclasses(class, site).is_empty() => Form::Import,
            form => form,
        };
        edge(Some(form));
        let full = self.full_name(class);
        // The class that declares the method, and the method's own name.
        let (owner, method) = match nested {
            true => (format!("{full}.N{class}"), format!("m{to}")),
            false => (full.clone(), member.clone()),
        };
        let (import, call) = match form {
            Form::Import => (Some(full), format!("C{class}.{member}")),
            Form::SamePackage => (None, format!("C{class}.{member}")),
            Form::PackageStar => (
                Some(format!("{}.*", self.packages[class])),
                format!("C{class}.{member}"),
            ),
            Form::ImportNested => (Some(owner), member),
            Form::NestedStar => (Some(format!("{full}.*")), member),
            Form::StaticImport => (Some(format!("static {owner}.{method}")), method),
            Form::StaticStar => (Some(format!("static {owner}.*")), method),
            Form::Qualified => (None, format!("{full}.{member}")),
            Form::QualifiedField => return format!("{full}.{member}().length"),
            Form::Inherited => (None, member),
            Form::Subclass => {
                let sub = *link.via.get(&self.subclasses(class, site));
                (Some(self.full_name(sub)), format!("C{sub}.{member}"))
            }
        };
        scope.imports.extend(import);
        format!("{call}()[0]")
    }

    /// ` extends C0`, importing `C0` if it is elsewhere.
    fn extends(&self, site: &Site, qualified: bool, scope: &mut Scope) -> String {
        let Some(parent) = scope.parent else {
            return String::new();
        };
        let full = self.full_name(parent);
        if qualified {
            return format!(" extends {full}");
        }
        if site.package != self.packages[parent] {
            scope.imports.insert(full);
        }
        format!(" extends C{parent}")
    }

    /// The whole repo with `change` applied to method `changed`, and its
    /// calls.
    fn render(&self, changed: usize, change: Change) -> (Tree, Vec<Edge>) {
        let mut edges = Vec::new();
        let mut tree = Tree::new();
        let all = self.plan.methods.len();
        for (c, class) in self.plan.classes.iter().enumerate() {
            let mut scope = Scope {
                parent: self.parents[c],
                ..Scope::default()
            };
            let mut site = Site {
                from: Caller::Method(0),
                package: self.packages[c],
                class: Some(c),
                limit: 0,
            };
            // Members of the class, and of its nested class.
            let (mut outer, mut inner) = (String::new(), String::new());
            let mut has_nested = false;
            for i in (0..all).filter(|&i| self.home[i] == c) {
                let method = &self.plan.methods[i];
                site.from = Caller::Method(i);
                site.limit = i;
                let calls: Vec<String> = method
                    .calls
                    .iter()
                    .filter(|_| i > 0)
                    .map(|l| self.call(&site, l, &mut scope, &mut edges))
                    .collect();
                has_nested |= method.nested;
                let change = if i == changed { change } else { Change::None };
                let literal = match change {
                    Change::None => i,
                    Change::Edit => i + 1000,
                    Change::Delete => continue,
                };
                let body = sum(&literal.to_string(), &calls);
                let members = if method.nested {
                    &mut inner
                } else {
                    &mut outer
                };
                *members += &format!(
                    "    public static int[] m{i}() {{\n        return new int[] {{ {body} }};\n    }}\n"
                );
            }
            if has_nested {
                outer += &format!("    public static class N{c} {{\n{inner}    }}\n");
            }
            let extends = self.extends(&site, class.qualified, &mut scope);
            let open = match class.kind {
                Kind::Class => format!("class C{c}{extends} {{\n"),
                Kind::Enum => format!("enum C{c} {{\n    ONE;\n"),
                Kind::Record => format!("record C{c}(int size) {{\n"),
                Kind::Interface => format!("interface C{c} {{\n"),
            };
            tree.insert(
                self.files[c].clone(),
                unit(site.package, &scope, &format!("public {open}{outer}}}\n")),
            );
        }
        for (i, test) in self.plan.tests.iter().enumerate() {
            let site = Site {
                from: Caller::Test(i),
                package: self.test_packages[i],
                class: None,
                limit: all,
            };
            let mut scope = Scope::default();
            let calls: Vec<String> = test
                .calls
                .iter()
                .map(|l| self.call(&site, l, &mut scope, &mut edges))
                .collect();
            let mut body = sum("0", &calls);
            let mut extends = self.extends(&site, false, &mut scope);
            if test.helper {
                let helper = format!(
                    "class H{i}{extends} {{\n    static int h{i}() {{\n        return {body};\n    }}\n}}\n"
                );
                tree.insert(
                    java("test", site.package, &format!("H{i}")),
                    unit(site.package, &scope, &helper),
                );
                scope = Scope::default();
                extends = String::new();
                body = format!("H{i}.h{i}()");
            }
            let name = test_name(&self.plan, i);
            tree.insert(
                self.tests[i].clone(),
                test_unit(site.package, scope, &name, &extends, &body),
            );
        }
        let solo = "public class Solo {\n    static int solo() {\n        return 1;\n    }\n}\n";
        tree.insert(SOLO.into(), unit("org.solo", &Scope::default(), solo));
        tree.insert(
            SOLO_TEST.into(),
            test_unit("org.solo", Scope::default(), "SoloTest", "", "Solo.solo()"),
        );
        tree.insert("pom.xml".into(), "<project></project>\n".into());
        (tree, edges)
    }

    /// The callers whose calls lead to one of `methods`, those included.
    /// With `by_class`, a call leads to every method of the callee's class.
    fn reaching(&self, methods: &[usize], by_class: bool) -> BTreeSet<Caller> {
        let mut seen: BTreeSet<Caller> = BTreeSet::new();
        let mut stack: Vec<Caller> = methods.iter().map(|&m| Caller::Method(m)).collect();
        while let Some(caller) = stack.pop() {
            if !seen.insert(caller) {
                continue;
            }
            let Caller::Method(m) = caller else {
                continue;
            };
            let calls = self.edges.iter().filter(|e| e.to == m);
            stack.extend(calls.map(|e| e.from));
            if by_class {
                stack.extend(self.methods_of(self.home[m]).map(Caller::Method));
            }
        }
        seen
    }

    fn methods_of(&self, class: usize) -> impl Iterator<Item = usize> + '_ {
        (0..self.home.len()).filter(move |&m| self.home[m] == class)
    }

    /// The test files among `callers`.
    fn test_files(&self, callers: &BTreeSet<Caller>) -> BTreeSet<&str> {
        callers
            .iter()
            .filter_map(|c| match c {
                Caller::Test(i) => Some(self.tests[*i].as_str()),
                Caller::Method(_) => None,
            })
            .collect()
    }

    /// The test files that reach one of `methods`.
    fn expected(&self, methods: &[usize]) -> BTreeSet<&str> {
        self.test_files(&self.reaching(methods, false))
    }

    /// Count the links on a path from `method` to a test.
    fn count(&self, method: usize, counts: &Counts) {
        let users = self.reaching(&[method], false);
        for e in &self.edges {
            let used = match e.from {
                Caller::Method(m) => !self.expected(&[m]).is_empty(),
                Caller::Test(_) => true,
            };
            if !used || !users.contains(&Caller::Method(e.to)) {
                continue;
            }
            match e.form {
                Some(form) => counts.hit(format!("{form:?}")),
                None => counts.hit("same class"),
            }
            if self.plan.methods[e.to].nested {
                counts.hit("nested");
            }
            counts.hit(format!("{:?}", self.plan.classes[self.home[e.to]].kind));
            if let Caller::Test(i) = e.from {
                let test = &self.plan.tests[i];
                counts.hit(if test.helper { "helper" } else { "direct" });
                counts.hit(if test.spec { "*Spec" } else { "*Test" });
            }
        }
    }

    /// Every single-method and whole-file change to the generated classes.
    fn changes(&self) -> Vec<ChangedEntity> {
        (0..self.plan.methods.len())
            .map(|m| ChangedEntity::entity(self.path(m), self.entity(m)))
            .chain(self.files.iter().map(ChangedEntity::file))
            .collect()
    }
}

/// The file of `class` in the source root of `tree` (`main` or `test`).
fn java(tree: &str, package: &str, class: &str) -> String {
    format!("src/{tree}/java/{}/{class}.java", package.replace('.', "/"))
}

fn test_name(plan: &Plan, test: usize) -> String {
    match plan.tests[test].spec {
        true => format!("T{test}Spec"),
        false => format!("T{test}Test"),
    }
}

/// A compilation unit.
fn unit(package: &str, scope: &Scope, class: &str) -> String {
    let imports: String = scope
        .imports
        .iter()
        .map(|i| format!("import {i};\n"))
        .collect();
    format!("package {package};\n\n{imports}\n// é\n{class}")
}

fn test_unit(package: &str, mut scope: Scope, name: &str, extends: &str, body: &str) -> String {
    scope.imports.insert("org.junit.jupiter.api.Test".into());
    let class = format!(
        "class {name}{extends} {{\n    @Test\n    void works() {{\n        assert {body} >= 0;\n    }}\n}}\n"
    );
    unit(package, &scope, &class)
}

fn sum(first: &str, calls: &[String]) -> String {
    let mut terms = vec![first];
    terms.extend(calls.iter().map(String::as_str));
    terms.join(" + ")
}

fn paths(selection: &Selection) -> BTreeSet<&str> {
    selection.tests.iter().map(|t| t.path.as_str()).collect()
}

/// Every test in `expected` is selected, `SoloTest` is not, and no path is
/// unmapped.
fn covers(
    what: &str,
    selection: &Selection,
    expected: &BTreeSet<&str>,
    tree: &Tree,
) -> Result<(), TestCaseError> {
    let got = paths(selection);
    prop_assert!(selection.unmapped.is_empty(), "{what}: {selection:?}");
    prop_assert!(
        expected.is_subset(&got),
        "{what}: missed {:?}\n{}",
        expected.difference(&got).collect::<Vec<_>>(),
        show(tree)
    );
    prop_assert!(!got.contains(SOLO_TEST), "{what}: SoloTest\n{}", show(tree));
    Ok(())
}

fn show(tree: &Tree) -> String {
    tree.iter()
        .filter(|(path, _)| !path.contains("/solo/"))
        .map(|(path, text)| format!("--- {path}\n{text}"))
        .collect()
}

#[test]
fn every_test_that_reaches_a_change_is_selected() {
    let counts = Counts::default();
    let strategy = (plan(), any::<Index>());
    TestRunner::new(config())
        .run(&strategy, |(plan, pick)| {
            let repo = Generated::new(plan);
            let changed = pick.index(repo.plan.methods.len());
            let path = repo.path(changed);
            let expected = repo.expected(&[changed]);
            let (old, _) = repo.render(changed, Change::None);

            for change in [Change::Edit, Change::Delete] {
                let (new, _) = repo.render(changed, change);
                let map = Dir::new(&new).map();
                let changes = diff_entities(path, &old[path], &new[path]);
                let named = changes
                    .iter()
                    .any(|c| c.entity == Some(repo.entity(changed)));
                let whole = change == Change::Delete && changes == [ChangedEntity::file(path)];
                prop_assert!(named || whole, "{changes:?}");
                let what = format!("{change:?} {}", repo.entity(changed));
                covers(&what, &map.affected(&changes), &expected, &new)?;
                if !expected.is_empty() {
                    counts.hit(format!("{change:?}"));
                }
                if change == Change::Delete {
                    continue;
                }

                let tests: BTreeSet<TestFile> = repo
                    .tests
                    .iter()
                    .map(String::as_str)
                    .chain([SOLO_TEST])
                    .map(|path| TestFile {
                        path: path.to_string(),
                        framework: Framework::JUnit,
                    })
                    .collect();
                prop_assert_eq!(map.tests(), tests.into_iter().collect::<Vec<_>>());

                for m in 0..repo.plan.methods.len() {
                    let name = repo.entity(m);
                    let selection = map.affected(&[ChangedEntity::entity(repo.path(m), &name)]);
                    covers(&name, &selection, &repo.expected(&[m]), &new)?;
                    repo.count(m, &counts);
                    if (1..repo.tests.len()).contains(&selection.tests.len()) {
                        counts.hit("some tests only");
                    }
                }
                for (c, file) in repo.files.iter().enumerate() {
                    let methods: Vec<usize> = repo.methods_of(c).collect();
                    let expected = repo.expected(&methods);
                    let selection = map.affected(&[ChangedEntity::file(file)]);
                    covers(file, &selection, &expected, &new)?;
                    if !expected.is_empty() {
                        counts.hit("whole file");
                    }
                }
                for change in [
                    ChangedEntity::entity(SOLO, "Solo.solo"),
                    ChangedEntity::file(SOLO),
                ] {
                    let selection = map.affected(&[change]);
                    prop_assert_eq!(paths(&selection), BTreeSet::from([SOLO_TEST]));
                }
            }
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    counts.at_least(20, ["Subclass"]);
    counts.at_least(
        45,
        FORMS
            .iter()
            .filter(|f| **f != Form::Subclass)
            .map(|f| format!("{f:?}")),
    );
    counts.at_least(80, ["Edit", "Delete"]);
    counts.at_least(
        170,
        [
            "same class",
            "Class",
            "Enum",
            "Record",
            "Interface",
            "nested",
            "helper",
            "direct",
            "*Spec",
            "*Test",
            "whole file",
            "some tests only",
        ],
    );
}

#[test]
fn plain_imports_select_exactly_the_tests_that_reach_the_class() {
    let counts = Counts::default();
    TestRunner::new(config())
        .run(&plain_plan(), |plan| {
            let repo = Generated::new(plan);
            let (tree, _) = repo.render(0, Change::None);
            let map = Dir::new(&tree).map();
            for (c, file) in repo.files.iter().enumerate() {
                let methods: Vec<usize> = repo.methods_of(c).collect();
                // The map's nodes are classes, so a call leads to all of one.
                let callers = repo.reaching(&methods, true);
                let expected = repo.test_files(&callers);
                let entities = methods
                    .iter()
                    .map(|&m| ChangedEntity::entity(file, repo.entity(m)));
                for change in entities.chain([ChangedEntity::file(file)]) {
                    let selection = map.affected(std::slice::from_ref(&change));
                    prop_assert!(selection.unmapped.is_empty(), "{selection:?}");
                    prop_assert_eq!(
                        paths(&selection),
                        expected.clone(),
                        "{:?}\n{}",
                        change,
                        show(&tree)
                    );
                    if (1..repo.tests.len()).contains(&expected.len()) {
                        counts.hit("some tests only");
                    }
                }
            }
            for form in repo.edges.iter().filter_map(|e| e.form) {
                counts.hit(format!("{form:?}"));
            }
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    counts.at_least(250, PLAIN.map(|f| format!("{f:?}")));
    counts.at_least(500, ["some tests only"]);
}

#[test]
fn write_order_does_not_matter() {
    let counts = Counts::default();
    let strategy = (plan(), prop::collection::vec(any::<u32>(), 32));
    TestRunner::new(config())
        .run(&strategy, |(plan, keys)| {
            let repo = Generated::new(plan);
            let (tree, _) = repo.render(0, Change::None);
            let mut order: Vec<_> = tree.iter().zip(&keys).collect();
            prop_assert_eq!(order.len(), tree.len());
            order.sort_by_key(|(_, key)| **key);
            if !order.windows(2).all(|w| w[0].0 < w[1].0) {
                counts.hit("another order");
            }
            let sorted = Dir::new(&tree).map();
            let shuffled = Dir::new(order.into_iter().map(|(file, _)| file)).map();
            prop_assert_eq!(sorted.tests(), shuffled.tests());
            for change in repo.changes() {
                let change = [change];
                prop_assert_eq!(sorted.affected(&change), shuffled.affected(&change));
            }
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    counts.at_least(200, ["another order"]);
}

#[derive(Debug, Clone)]
enum Damage {
    Truncate,
    Splice(Vec<&'static str>),
    NotUtf8,
}

const SOUP: [&str; 24] = [
    "class", "import", "static", "package", "extends", "enum", "record", "{", "}", "(", ")", ".",
    "*", ";\n", "@", "@Test", "C0", "N0", "<", "\"", "/*", "é", "\0", "\\u",
];

fn damage() -> impl Strategy<Value = Damage> {
    prop_oneof![
        Just(Damage::Truncate),
        prop::collection::vec(prop::sample::select(&SOUP[..]), 1..12).prop_map(Damage::Splice),
        Just(Damage::NotUtf8),
    ]
}

#[test]
fn broken_files_never_panic() {
    let counts = Counts::default();
    let strategy = (plan(), any::<Index>(), any::<Index>(), damage());
    TestRunner::new(config())
        .run(&strategy, |(plan, file, at, damage)| {
            let repo = Generated::new(plan);
            let (tree, _) = repo.render(0, Change::None);
            let path = file.get(&tree.keys().collect::<Vec<_>>()).to_string();
            let old = &tree[&path];
            let cuts: Vec<usize> = (0..=old.len())
                .filter(|&i| old.is_char_boundary(i))
                .collect();
            let (head, tail) = old.split_at(*at.get(&cuts));
            let new = match &damage {
                Damage::Truncate => head.as_bytes().to_vec(),
                Damage::Splice(soup) => [head, &soup.join(" "), tail].concat().into_bytes(),
                Damage::NotUtf8 => [head.as_bytes(), b"\xff\xfe", tail.as_bytes()].concat(),
            };
            let dir = Dir::new(&tree);
            dir.write(&path, &new);
            let map = dir.map();
            let new = String::from_utf8_lossy(&new);
            let mut changes = diff_entities(&path, old, &new);
            changes.extend(diff_entities(&path, &new, old));
            map.affected(&changes);
            for change in repo.changes() {
                map.affected(&[change]);
            }
            counts.hit(match damage {
                Damage::Truncate => "truncated",
                Damage::Splice(_) => "spliced",
                Damage::NotUtf8 => "not UTF-8",
            });
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    counts.at_least(40, ["truncated", "spliced", "not UTF-8"]);
}

/// The tests a change to `entity` of the file at `path` selects.
fn select(files: &[(&str, &str)], path: &str, entity: &str) -> Vec<String> {
    let tree: Tree = files
        .iter()
        .map(|(path, text)| (path.to_string(), text.to_string()))
        .collect();
    let map = Dir::new(&tree).map();
    let selection = map.affected(&[ChangedEntity::entity(path, entity)]);
    selection.tests.into_iter().map(|t| t.path).collect()
}

/// Bugs the property found: a fully qualified name inside a longer
/// expression or type links to its class `C`, and not to its neighbour `D`.
#[test]
fn qualified_names_inside_longer_ones_are_linked() {
    let (c, d) = (
        "src/main/java/com/acme/C.java",
        "src/main/java/com/acme/D.java",
    );
    let test = "src/test/java/com/acme/app/CTest.java";
    let c_text = "package com.acme;
public class C<T> {
    public static final C[] ALL = {};
    public int v;
    public class In {}
    public static int[] m() { return new int[0]; }
}
";
    let d_text =
        "package com.acme;\npublic class D {\n    public static int m() { return 1; }\n}\n";
    for code in [
        "int x = com.acme.C.m().length;",
        "int x = new com.acme.C().v;",
        "int x = com.acme.C.ALL[0].v;",
        "com.acme.C<String>.In x = null;",
        "com.acme.@Ann C x = null;",
        "int x = com.acme./* why */C.ALL.length;",
        "int x = com.acme.C.m().getClass().getName().length();",
    ] {
        let text = format!(
            "package com.acme.app;\nimport org.junit.Test;\npublic class CTest {{\n    @Test\n    public void t() {{ {code} }}\n}}\n"
        );
        let files = [(c, c_text), (d, d_text), (test, text.as_str())];
        assert_eq!(select(&files, c, "C.m"), [test], "{code}");
        assert!(select(&files, d, "D.m").is_empty(), "D: {code}");
    }
}
