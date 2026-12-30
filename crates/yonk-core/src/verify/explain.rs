//! Why a test was selected: the shortest chain of entities from a changed
//! entity to a test file. Owned by bead `yonk-85m.11`.
//!
//! [`TestMap::explain`] walks the same dependency graph that
//! [`TestMap::affected`] walks, breadth first from the changed entity, and
//! returns the first path that lands in each test file. Neighbours are
//! visited in `(path, entity)` order, so among several shortest paths the
//! lexicographically smallest one (compared hop by hop) wins and the output
//! is stable across runs and builds.

use super::{normalize_path, support, top_symbol, ChangedEntity, TestFile, TestMap};
use serde::Serialize;
use std::collections::{BTreeSet, VecDeque};

/// One step of an explanation: an entity, or a file's top-level code.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct Hop {
    /// Repo-relative path with `/` separators.
    pub path: String,
    /// The top-level symbol (`f`, `Class`), a class member the map splits
    /// out (`Class.method`, Python), or `None` for the file's top-level
    /// code (its `<module>` node).
    pub entity: Option<String>,
}

/// The path from a change to one test it reaches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Explanation {
    pub test: TestFile,
    /// From the changed entity (first) to a node of the test file (last).
    /// Each hop depends directly on the one before it, except that a
    /// deleted name the walk starts from the users of (a deleted plain
    /// Python def, TS/JS function, Go name or Java type) is followed by the user that noticed.
    pub hops: Vec<Hop>,
}

impl TestMap {
    /// For every test `change` reaches, the shortest dependency path from the
    /// change to that test, sorted by test path. Ties between paths of the
    /// same length are broken lexicographically by `(path, entity)` per hop.
    /// Empty if the change's path is not in the map (see
    /// [`super::Selection::unmapped`]) or no test reaches it.
    pub fn explain_all(&self, change: &ChangedEntity) -> Vec<Explanation> {
        let Some(seed) = self.seed(change) else {
            return Vec::new();
        };
        if !self.graph.has_mentions() {
            return self.explain_walk(&seed, None, |_| true);
        }
        // A split-out class member's mentions count only for a test that
        // reaches the member's class (see `Graph::reaching`): walk once per
        // affected test, with the classes that test reaches.
        let mut out = Vec::new();
        for test in self.affected(std::slice::from_ref(change)).tests {
            let Some(&file) = self.index.get(&test.path) else {
                continue;
            };
            let (reached, _) = self.graph.closure(file, |_| false);
            out.extend(self.explain_walk(&seed, Some(&reached), |f| f == file));
        }
        out
    }

    /// [`TestMap::explain_all`] over the walk from `seed` that follows a
    /// member's mentions where `classes` (or always, with `None`) has its
    /// class, for the test files `want` keeps.
    fn explain_walk(
        &self,
        seed: &Seed,
        classes: Option<&[bool]>,
        want: impl Fn(u32) -> bool,
    ) -> Vec<Explanation> {
        let parent = self.bfs(&seed.nodes, classes);
        // The first node of each test file in BFS order is the closest one.
        let mut best: Vec<Option<u32>> = vec![None; self.files.len()];
        let mut found = Vec::new();
        for &n in &parent.order {
            let file = self.graph.file_of(n);
            if self.files[file as usize].test.is_some()
                && best[file as usize].is_none()
                && want(file)
            {
                best[file as usize] = Some(n);
                found.push(file);
            }
        }
        let mut out: Vec<Explanation> = found
            .into_iter()
            .filter_map(|file| {
                let f = &self.files[file as usize];
                Some(Explanation {
                    test: TestFile {
                        path: f.path.clone(),
                        framework: f.test?,
                    },
                    hops: self.hops(seed, &parent.from, best[file as usize]?),
                })
            })
            .collect();
        out.sort_by(|a, b| a.test.path.cmp(&b.test.path));
        out
    }

    /// The shortest dependency path from `change` to the test file `test`
    /// (repo-relative), or `None` if `test` is not a test file the change
    /// reaches.
    pub fn explain(&self, change: &ChangedEntity, test: &str) -> Option<Vec<Hop>> {
        let test = normalize_path(test);
        self.explain_all(change)
            .into_iter()
            .find(|e| e.test.path == test)
            .map(|e| e.hops)
    }

    /// The graph nodes a change starts from, resolved exactly as
    /// [`TestMap::affected`] does (a deleted plain Python def or TS/JS function seeds the
    /// code that can notice it, not its whole file; a deleted Java type seeds both), so explanations cover
    /// the tests `affected` selects. `None` if the path is not in the map.
    fn seed(&self, change: &ChangedEntity) -> Option<Seed> {
        let path = normalize_path(&change.path);
        let &file = self.index.get(&path)?;
        let mut nodes = self.seeds(std::slice::from_ref(change), &mut BTreeSet::new());
        nodes.sort_unstable();
        nodes.dedup();
        // A name the file no longer defines whose walk starts somewhere
        // other than the file's top-level code: name it as the first hop.
        let moved = !change.removed_types.is_empty();
        let origin = change
            .entity
            .as_deref()
            .filter(|name| {
                self.entity_node(file, name).is_none() && nodes != [self.graph.module(file)]
            })
            .map(|name| {
                let lang = support(self.files[file as usize].lang);
                let symbol = lang.map_or_else(|| top_symbol(None, name), |l| l.symbol(None, name));
                Hop {
                    path,
                    entity: Some(symbol.to_string()),
                }
            })
            // Java types that went with a change to the file or its package.
            .or_else(|| moved.then(|| self.hop(self.graph.module(file))));
        Some(Seed { nodes, origin })
    }

    /// Breadth-first walk over dependents from `seed`, and over the nodes
    /// mentioning a split-out member whose class `classes` marks. Node ids
    /// follow hop order (files sorted by path, each file's `<module>` node
    /// first, then its `#names` node, then its symbols sorted by name;
    /// pinned by `node_ids_follow_hop_order`) and dependents are visited in
    /// id order, so the first parent recorded for a node lies on the
    /// lexicographically smallest shortest path to it.
    fn bfs(&self, seeds: &[u32], classes: Option<&[bool]>) -> Walk {
        let mut from = vec![None; self.graph.len()];
        let mut seen = vec![false; self.graph.len()];
        let mut order = Vec::new();
        let mut queue = VecDeque::new();
        for &s in seeds {
            if !seen[s as usize] {
                seen[s as usize] = true;
                queue.push_back(s);
            }
        }
        while let Some(n) = queue.pop_front() {
            order.push(n);
            let mut next: Vec<u32> = self.graph.dependents(n).to_vec();
            if let (Some((class, by)), Some(c)) = (self.graph.mentioned_by(n), classes) {
                if c[class as usize] {
                    next.extend(by.iter().copied().flatten());
                    next.sort_unstable();
                    next.dedup();
                }
            }
            for d in next {
                if !seen[d as usize] {
                    seen[d as usize] = true;
                    from[d as usize] = Some(n);
                    queue.push_back(d);
                }
            }
        }
        Walk { from, order }
    }

    /// The hops from the walk's seed (after `seed`'s origin, if any) to
    /// `end`.
    fn hops(&self, seed: &Seed, from: &[Option<u32>], end: u32) -> Vec<Hop> {
        let mut hops = vec![self.hop(end)];
        let mut n = end;
        while let Some(p) = from[n as usize] {
            hops.push(self.hop(p));
            n = p;
        }
        if hops.last() != seed.origin.as_ref() {
            hops.extend(seed.origin.clone());
        }
        hops.reverse();
        hops
    }

    /// The `(path, entity)` of node `n`.
    fn hop(&self, n: u32) -> Hop {
        let file = self.graph.file_of(n);
        let f = &self.files[file as usize];
        let entity = if n == self.graph.module(file) {
            None
        } else if n == self.graph.names(file) {
            Some(super::scan::NAMES.to_string())
        } else {
            f.scan
                .iter()
                .flat_map(|s| &s.symbols)
                .find(|s| self.graph.node(file, &s.name) == Some(n))
                .map(|s| s.name.clone())
        };
        Hop {
            path: f.path.clone(),
            entity,
        }
    }
}

/// Where an explanation starts: the nodes [`TestMap::affected`] seeds
/// (sorted), and the deleted name they stand for, if it has no node.
struct Seed {
    nodes: Vec<u32>,
    origin: Option<Hop>,
}

/// A breadth-first walk: each node's parent, and the nodes in visit order.
struct Walk {
    from: Vec<Option<u32>>,
    order: Vec<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixture(lang: &str) -> TestMap {
        let dir = crate::test_support::manifest_dir()
            .join("src/verify/fixtures")
            .join(lang);
        TestMap::build(&dir, None).expect("fixture builds")
    }

    fn hops(list: &[(&str, Option<&str>)]) -> Vec<Hop> {
        list.iter()
            .map(|(p, e)| Hop {
                path: p.to_string(),
                entity: e.map(str::to_string),
            })
            .collect()
    }

    /// `(changed entity, test, expected hops or None for no path)`.
    type Case<'a> = (
        &'a str,
        &'a str,
        &'a str,
        Option<&'a [(&'a str, Option<&'a str>)]>,
    );

    #[test]
    fn explains_direct_two_hop_and_missing_paths() {
        let cases: &[(&str, Case)] = &[
            // Direct import: the test block calls `add`.
            (
                "ts",
                (
                    "src/math.ts",
                    "add",
                    "tests/add.test.ts",
                    Some(&[
                        ("src/math.ts", Some("add")),
                        ("tests/add.test.ts", Some("test('add')")),
                    ]),
                ),
            ),
            // Two hops: `mul` -> `fmt` (through the `export *` barrel,
            // which resolves straight to its source) -> the test.
            (
                "ts",
                (
                    "src/math.ts",
                    "mul",
                    "tests/fmt.spec.ts",
                    Some(&[
                        ("src/math.ts", Some("mul")),
                        ("src/format.ts", Some("fmt")),
                        ("tests/fmt.spec.ts", Some("test('fmt')")),
                    ]),
                ),
            ),
            // Three hops: `add` -> `mul` -> `fmt` -> the test.
            (
                "ts",
                (
                    "src/math.ts",
                    "add",
                    "tests/fmt.spec.ts",
                    Some(&[
                        ("src/math.ts", Some("add")),
                        ("src/math.ts", Some("mul")),
                        ("src/format.ts", Some("fmt")),
                        ("tests/fmt.spec.ts", Some("test('fmt')")),
                    ]),
                ),
            ),
            // No path: nothing uses `other`, and `shout` doesn't reach `add`.
            (
                "ts",
                ("src/greet.ts", "other", "src/__tests__/greet.ts", None),
            ),
            ("ts", ("src/math.ts", "add", "tests/shout.test.ts", None)),
            // Not a test file at all.
            ("ts", ("src/math.ts", "add", "src/format.ts", None)),
        ];
        for (lang, (path, entity, test, want)) in cases {
            let map = fixture(lang);
            let got = map.explain(&ChangedEntity::entity(*path, *entity), test);
            assert_eq!(got, want.map(hops), "{lang}: {path}::{entity} -> {test}");
        }
    }

    #[test]
    fn explain_all_covers_exactly_the_affected_tests() {
        for lang in ["ts", "py", "go", "py-members", "ts-members"] {
            let map = fixture(lang);
            for file in map.files.iter().filter(|f| f.test.is_none()) {
                let symbols: Vec<String> = file
                    .scan
                    .iter()
                    .flat_map(|s| &s.symbols)
                    .map(|s| s.name.clone())
                    .collect();
                let changes = symbols
                    .iter()
                    .map(|s| ChangedEntity::entity(file.path.clone(), s.clone()))
                    .chain([
                        ChangedEntity::file(file.path.clone()),
                        // Deleted names: a whole-file change, Go's users
                        // that spell it, a plain Python def's namers.
                        ChangedEntity::entity(file.path.clone(), "gone"),
                        ChangedEntity::removed_plain_def(file.path.clone(), "gone"),
                    ]);
                for change in changes {
                    let explained = map.explain_all(&change);
                    let tests: Vec<TestFile> = explained.iter().map(|e| e.test.clone()).collect();
                    assert_eq!(
                        tests,
                        map.affected(std::slice::from_ref(&change)).tests,
                        "{change:?}"
                    );
                    for e in &explained {
                        assert_eq!(e.hops.first().map(|h| &h.path), Some(&file.path));
                        assert_eq!(e.hops.last().map(|h| &h.path), Some(&e.test.path));
                    }
                }
            }
        }
    }

    /// The tie-break in [`TestMap::bfs`] relies on node ids sorting like
    /// their hops.
    #[test]
    fn node_ids_follow_hop_order() {
        for lang in ["ts", "py", "go", "py-members", "ts-members"] {
            let map = fixture(lang);
            let all: Vec<Hop> = (0..map.graph.len() as u32).map(|n| map.hop(n)).collect();
            assert!(all.windows(2).all(|w| w[0] < w[1]), "{lang}: {all:?}");
        }
    }

    #[test]
    fn unknown_path_explains_nothing() {
        let map = fixture("ts");
        let change = ChangedEntity::entity("src/gone.ts", "add");
        assert!(map.explain_all(&change).is_empty());
        assert_eq!(map.explain(&change, "tests/add.test.ts"), None);
    }

    /// A scratch repo under the system temp dir, removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str, files: &[(&str, &str)]) -> Scratch {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            let dir = std::env::temp_dir().join(format!(
                "yonk-explain-{name}-{}-{nanos}",
                std::process::id()
            ));
            for (path, text) in files {
                let p = dir.join(path);
                std::fs::create_dir_all(p.parent().expect("has parent")).expect("mkdir");
                std::fs::write(p, text).expect("write");
            }
            Scratch(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn deleted_ecma_function_is_explained_like_affected() {
        let repo = Scratch::new(
            "jsremoved",
            &[
                ("lib.js", "export const kept=1"),
                ("use.test.ts", "import {gone} from './lib'"),
                ("load.test.js", "import './lib'"),
            ],
        );
        let map = TestMap::build(&repo.0, None).unwrap();
        let change = ChangedEntity::removed_plain_def("lib.js", "gone");
        let tests: Vec<_> = map
            .explain_all(&change)
            .into_iter()
            .map(|e| e.test)
            .collect();
        assert_eq!(tests, map.affected(&[change]).tests);
        assert_eq!(tests.len(), 1);
    }

    /// A deleted plain Python def (bead yonk-iedt) is explained from the
    /// code that can notice it, as `affected` selects it: not through the
    /// hub that every test loads, and with a path for a test that only
    /// spells the name in a string.
    #[test]
    fn deleted_plain_python_def_is_explained_like_affected() {
        let repo = Scratch::new(
            "pyremoved",
            &[
                ("pkg/__init__.py", ""),
                (
                    "pkg/tags.py",
                    "class Tag:\n    pass\n\n\ndef ios():\n    return 1\n",
                ),
                (
                    "pkg/utils.py",
                    "from .tags import Tag\n\n\ndef parse():\n    return Tag()\n",
                ),
                (
                    "pkg/caller.py",
                    "from . import tags\n\n\ndef call():\n    return tags.gone()\n",
                ),
                (
                    "tests/test_utils.py",
                    "from pkg.utils import parse\n\n\ndef test_parse():\n    parse()\n",
                ),
                (
                    "tests/test_caller.py",
                    "from pkg.caller import call\n\n\ndef test_call():\n    call()\n",
                ),
                (
                    "tests/test_named.py",
                    "from pkg.tags import gone\n\n\ndef test_gone():\n    gone()\n",
                ),
                (
                    "tests/test_patched.py",
                    "import pkg.utils\n\n\ndef test_patch(monkeypatch):\n    \
                     monkeypatch.setattr(\"pkg.tags.gone\", None)\n",
                ),
            ],
        );
        let map = TestMap::build(&repo.0, None).expect("builds");
        let change = ChangedEntity::removed_plain_def("pkg/tags.py", "gone");
        let explained = map.explain_all(&change);
        let tests: Vec<TestFile> = explained.iter().map(|e| e.test.clone()).collect();
        assert_eq!(tests, map.affected(std::slice::from_ref(&change)).tests);
        let got: Vec<(&str, &[Hop])> = explained
            .iter()
            .map(|e| (e.test.path.as_str(), e.hops.as_slice()))
            .collect();
        let gone = ("pkg/tags.py", Some("gone"));
        let want_caller = hops(&[
            gone,
            ("pkg/caller.py", Some("call")),
            ("tests/test_caller.py", Some("test_call")),
        ]);
        let want_named = hops(&[gone, ("tests/test_named.py", None)]);
        let want_patched = hops(&[gone, ("tests/test_patched.py", Some("test_patch"))]);
        assert_eq!(
            got,
            [
                ("tests/test_caller.py", want_caller.as_slice()),
                ("tests/test_named.py", want_named.as_slice()),
                ("tests/test_patched.py", want_patched.as_slice()),
            ]
        );
        assert_eq!(map.explain(&change, "tests/test_utils.py"), None);
        // Without the flag the deletion is still a whole-file change, and
        // the explanation starts from the file's top-level code.
        let whole = ChangedEntity::entity("pkg/tags.py", "gone");
        assert_eq!(
            map.explain(&whole, "tests/test_utils.py"),
            map.explain(&ChangedEntity::file("pkg/tags.py"), "tests/test_utils.py")
        );
        assert_eq!(
            map.explain(&whole, "tests/test_utils.py")
                .and_then(|h| h.first().cloned()),
            Some(Hop {
                path: "pkg/tags.py".into(),
                entity: None
            })
        );
    }

    #[test]
    fn ties_break_lexicographically() {
        // Two equally short paths from `base` to the test, through `zeta`
        // and `alpha` (and through files `b.ts` and `a.ts`). `zeta` is
        // declared first, so it gets the lower node id; the explanation must
        // still go through `alpha`, and through `a.ts` before `b.ts`.
        let repo = Scratch::new(
            "ties",
            &[
                ("base.ts", "export function base() { return 1; }\n"),
                (
                    "mid.ts",
                    "import { base } from './base';\n\
                     export function zeta() { return base(); }\n\
                     export function alpha() { return base(); }\n",
                ),
                (
                    "t.test.ts",
                    "import { zeta, alpha } from './mid';\n\
                     test('m', () => { zeta(); alpha(); });\n",
                ),
                (
                    "z.ts",
                    "import { base } from './base';\nexport function viaZ() { return base(); }\n",
                ),
                (
                    "y.ts",
                    "import { base } from './base';\nexport function viaY() { return base(); }\n",
                ),
                (
                    "u.test.ts",
                    "import { viaZ } from './z';\nimport { viaY } from './y';\n\
                     test('u', () => { viaZ(); viaY(); });\n",
                ),
            ],
        );
        let change = ChangedEntity::entity("base.ts", "base");
        for _ in 0..3 {
            let map = TestMap::build(&repo.0, None).expect("builds");
            assert_eq!(
                map.explain(&change, "t.test.ts"),
                Some(hops(&[
                    ("base.ts", Some("base")),
                    ("mid.ts", Some("alpha")),
                    ("t.test.ts", Some("test('m')")),
                ]))
            );
            assert_eq!(
                map.explain(&change, "u.test.ts"),
                Some(hops(&[
                    ("base.ts", Some("base")),
                    ("y.ts", Some("viaY")),
                    ("u.test.ts", Some("test('u')")),
                ]))
            );
        }
    }
}
