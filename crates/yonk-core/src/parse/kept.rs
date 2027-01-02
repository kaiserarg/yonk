//! The syntax trees of texts that were parsed before.
//!
//! One `yonk merge` asks for the tree of the same text many times: the merge
//! itself, the rules that read its result, the checks and the conflict packets
//! each start from the text. Inside [`reuse_trees`] a text is parsed once.
//!
//! Only trees are kept, and never what a pack collects from them, as that also
//! depends on what the merge asks for ([`super::KeepWhole`]). A tree depends on
//! the grammar and the text alone. Nothing is kept of a parse that failed: it may
//! have been cancelled by the clock.

use super::{ParseError, Tree};
use std::cell::{Cell, RefCell};
use std::sync::{Arc, Mutex};

/// How many bytes of source the kept trees may come from, in all. A tree takes
/// many times the memory of its source. Enough for the versions of a large file
/// and the files it is compared with.
const BUDGET_BYTES: usize = 4 * 1024 * 1024;

#[derive(Default)]
struct Trees {
    /// The grammar's slot, the source and its tree. The last one used is last.
    trees: Vec<(usize, Box<str>, Tree)>,
    bytes: usize,
}

impl Trees {
    /// Where the tree is. Lengths are compared first, so this reads few texts.
    fn find(&self, slot: usize, src: &str) -> Option<usize> {
        let mut trees = self.trees.iter();
        trees.rposition(|(s, text, _)| *s == slot && **text == *src)
    }

    fn get(&mut self, slot: usize, src: &str) -> Option<Tree> {
        let at = self.find(slot, src)?;
        self.trees[at..].rotate_left(1);
        self.trees.last().map(|(_, _, tree)| tree.clone())
    }

    fn put(&mut self, slot: usize, src: &str, tree: &Tree, budget: usize) {
        // Two threads may have parsed the same text.
        if src.len() > budget || self.find(slot, src).is_some() {
            return;
        }
        self.trees.push((slot, src.into(), tree.clone()));
        self.bytes += src.len();
        let mut drop = 0;
        while self.bytes > budget {
            self.bytes -= self.trees[drop].1.len();
            drop += 1;
        }
        self.trees.drain(..drop);
    }
}

/// The trees that the threads of one [`reuse_trees`] share.
#[derive(Clone, Default)]
pub(crate) struct Kept(Option<Arc<Mutex<Trees>>>);

thread_local! {
    static KEPT: RefCell<Kept> = const { RefCell::new(Kept(None)) };
    static REUSED: Cell<usize> = const { Cell::new(0) };
}

/// How many parses kept trees have saved this thread. Only for tests.
#[doc(hidden)]
pub fn trees_reused() -> usize {
    REUSED.get()
}

impl Kept {
    /// Whether trees are kept: inside [`reuse_trees`].
    pub(super) fn is_on(&self) -> bool {
        self.0.is_some()
    }

    /// None yet, for a helper thread that reads other texts than this one.
    pub(super) fn apart(&self) -> Self {
        Kept(self.0.as_ref().map(|_| Arc::default()))
    }

    /// Those of this thread, for a helper thread it starts.
    pub(crate) fn here() -> Self {
        KEPT.try_with(|k| k.borrow().clone()).unwrap_or_default()
    }

    /// Run `f` with these, then with what the thread had before.
    pub(crate) fn with<T>(&self, f: impl FnOnce() -> T) -> T {
        struct Restore(Kept);
        impl Drop for Restore {
            fn drop(&mut self) {
                let _ = KEPT.try_with(|k| k.replace(std::mem::take(&mut self.0)));
            }
        }
        let outer = KEPT.try_with(|k| k.replace(self.clone()));
        let _restore = Restore(outer.unwrap_or_default());
        f()
    }
}

/// Run `f`, which merges or checks one thing, and parse each text only once in
/// it: on this thread and on the helper threads that parse for it. The results
/// are the same. The trees are freed at the end.
pub fn reuse_trees<T>(f: impl FnOnce() -> T) -> T {
    Kept(Some(Arc::default())).with(f)
}

/// [`reuse_trees`] for a process that ends after `f`: the trees are not freed.
/// For a large file that takes as long as parsing it, and gains nothing.
pub fn reuse_trees_until_exit<T>(f: impl FnOnce() -> T) -> T {
    let kept = Kept(Some(Arc::default()));
    let out = kept.with(f);
    std::mem::forget(kept);
    out
}

/// The tree of `src` in the grammar at `slot`: a kept one, else from `parse`.
pub(super) fn tree(
    slot: usize,
    src: &str,
    parse: impl FnOnce() -> Result<Tree, ParseError>,
) -> Result<Tree, ParseError> {
    let Some(kept) = Kept::here().0 else {
        return parse();
    };
    // A lock that a panic poisoned only means a parse more.
    if let Some(tree) = kept.lock().ok().and_then(|mut k| k.get(slot, src)) {
        let _ = REUSED.try_with(|n| n.set(n.get() + 1));
        return Ok(tree);
    }
    let tree = parse()?;
    if let Ok(mut kept) = kept.lock() {
        kept.put(slot, src, &tree, BUDGET_BYTES);
    }
    Ok(tree)
}

#[cfg(test)]
mod tests {
    use super::super::{
        parse_entities, parse_entities_many, with_parse_threads, KeepWhole, ParseThreads,
        CACHED_PARSES,
    };
    use super::*;
    use crate::Language;

    /// How many parses `f` ran on this thread.
    fn parses(f: impl FnOnce()) -> usize {
        let before = CACHED_PARSES.with(Cell::get);
        f();
        CACHED_PARSES.with(Cell::get) - before
    }

    #[test]
    fn a_text_is_parsed_once_and_gives_the_same_entities() {
        let cases = [
            (Language::Python, "def f():\n    return 1"),
            (Language::TypeScript, "class A { b() {} }\nf(1);\n"),
            (Language::Go, "package p\n\nfunc F() {}\n"),
        ];
        for (lang, src) in cases {
            let fresh = parse_entities(lang, src);
            assert!(fresh.is_ok());
            let twice = || {
                assert_eq!(parse_entities(lang, src), fresh);
                assert_eq!(parse_entities(lang, src), fresh);
            };
            assert_eq!(parses(twice), 2, "{lang:?}: nothing is kept outside");
            assert_eq!(parses(|| reuse_trees(twice)), 1, "{lang:?}");
            assert_eq!(parses(twice), 2, "{lang:?}: nothing is kept after");
        }
    }

    /// A `.ts` and a `.tsx` file with the same text have other trees.
    #[test]
    fn each_grammar_has_its_own_trees() {
        let src = "const a = <T>b;\n";
        reuse_trees(|| {
            for _ in 0..2 {
                assert!(parse_entities(Language::TypeScript, src).is_ok());
                assert!(parse_entities(Language::Tsx, src).is_err());
            }
        });
    }

    #[test]
    fn a_kept_tree_is_read_as_this_parse_asks() {
        let src = "interface I {\n  a: string;\n  b: string;\n}\n";
        let whole = || {
            let _whole = KeepWhole::new(["I".to_string()].into());
            parse_entities(Language::TypeScript, src)
        };
        let (split, kept_whole) = (parse_entities(Language::TypeScript, src), whole());
        assert_ne!(split, kept_whole);
        reuse_trees(|| {
            assert_eq!(parse_entities(Language::TypeScript, src), split);
            assert_eq!(whole(), kept_whole);
            assert_eq!(parse_entities(Language::TypeScript, src), split);
        });
    }

    #[test]
    fn helper_threads_keep_their_trees_for_the_others() {
        let srcs = ["def a(): pass\n", "def b(): pass\n", "def c(): pass\n"];
        reuse_trees(|| {
            let all = with_parse_threads(ParseThreads::Always, || {
                parse_entities_many(Language::Python, srcs)
            });
            assert!(all.iter().all(Result::is_ok));
            let again = || {
                for src in srcs {
                    assert!(parse_entities(Language::Python, src).is_ok());
                }
            };
            assert_eq!(parses(again), 0);
        });
    }

    #[test]
    fn trees_parsed_ahead_are_there_when_asked_for() {
        let srcs = ["a = 1\n", "b = 1\n"];
        let ahead = || {
            with_parse_threads(ParseThreads::Always, || {
                super::super::parse_ahead(Language::Python, srcs)
            })
        };
        let ask = || {
            for src in srcs {
                assert!(parse_entities(Language::Python, src).is_ok());
            }
        };
        reuse_trees(|| {
            // This thread parses the first one itself.
            assert_eq!(parses(ahead), 1);
            assert_eq!(parses(ask), 0);
        });
        assert_eq!(parses(ahead), 0, "nothing would be kept");
    }

    #[test]
    fn the_least_used_trees_go_first() {
        let grammar = super::super::grammar_for(Language::Python);
        let slot = grammar.map_or(0, |g| g.slot);
        let of = |src: &str| {
            let parsed = super::super::parse_with_tree(Language::Python, src);
            parsed.unwrap_or_else(|e| panic!("{e}")).tree
        };
        let mut trees = Trees::default();
        for src in ["a = 1\n", "b = 1\n"] {
            trees.put(slot, src, &of(src), 12);
        }
        assert!(trees.get(slot, "a = 1\n").is_some());
        trees.put(slot, "c = 1\n", &of("c = 1\n"), 12);
        let held = ["a = 1\n", "b = 1\n", "c = 1\n"].map(|s| trees.find(slot, s).is_some());
        assert_eq!(held, [true, false, true]);
        assert_eq!(trees.bytes, 12);
        // One that is too large is not kept, and pushes nothing out.
        trees.put(slot, "long = 12345\n", &of("long = 12345\n"), 12);
        assert_eq!(trees.trees.len(), 2);
    }
}
