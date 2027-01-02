//! One side gives the lifetime of a Rust `impl` another name, as cargo did in
//! its rename of `config` to `gctx`; the other side edits the same `impl`. The
//! `impl` used to read as deleted and added again, and all of it conflicted.
use std::path::Path;
use yonk_core::{merge::MergeOptions, merge_files, MergeOutcome};

/// The rename changes most of `new` and a line of `query` and of `load`.
const BASE: &str = "\
pub struct Source<'cfg> {
    config: &'cfg Config,
    index: Index<'cfg>,
}

impl<'cfg> Source<'cfg> {
    pub fn new(config: &'cfg Config) -> Source<'cfg> {
        let index = Index::new(config);
        Source { config, index }
    }

    fn query(&mut self, kind: Kind) -> bool {
        let mut pending = false;
        if self.index.is_empty() {
            pending = true;
        }
        if kind == Kind::Fuzzy {
            self.index.sort();
            self.config.shell().warn(\"fuzzy\");
            pending = self.index.search(pending);
        }
        pending
    }
}

impl<'cfg> Registry for Source<'cfg> {
    fn path(&self) -> &'cfg Path {
        self.config.path()
    }

    fn load(&self, name: &str) -> Option<Entry> {
        let dir = self.config.dir();
        let found = self.index.load(name)?;
        found.checked().then_some(found)
    }
}

fn size(config: &Config) -> u64 {
    config.size()
}
";

fn renamed(text: &str) -> String {
    text.replace("'cfg", "'gctx")
        .replace("&Config", "&Context")
        .replace("'gctx Config", "'gctx Context")
        .replace("config", "gctx")
}

fn edit(text: &str, from: &str, to: &str) -> String {
    assert_eq!(text.matches(from).count(), 1, "{from:?}");
    text.replace(from, to)
}

/// The merge in both side orders: the clean text, or `None` for a conflict.
fn merge(base: &str, a: &str, b: &str) -> [Option<String>; 2] {
    [[a, b], [b, a]].map(|[ours, theirs]| {
        let opts = MergeOptions::default();
        match merge_files(Path::new("a.rs"), base, ours, theirs, &opts).unwrap() {
            MergeOutcome::Clean(text) => Some(text),
            MergeOutcome::Conflict { .. } => None,
        }
    })
}

/// cargo e08a81333c.
#[test]
fn an_edit_in_an_impl_whose_lifetime_the_other_side_renamed_merges_clean() {
    for (from, to) in [
        (
            "kind == Kind::Fuzzy",
            "kind == Kind::Alternatives || kind == Kind::Normalized",
        ),
        ("found.checked()", "found.verified()"),
        // A new method that doesn't use the lifetime, in either `impl`.
        (
            "    fn query(",
            "    fn len(&self) -> usize {\n        self.index.len()\n    }\n\n    fn query(",
        ),
        (
            "    fn load(",
            "    fn len(&self) -> usize {\n        self.index.len()\n    }\n\n    fn load(",
        ),
    ] {
        let theirs = edit(BASE, from, to);
        let want = edit(&renamed(BASE), from, to);
        let got = merge(BASE, &renamed(BASE), &theirs);
        assert_eq!(got, [Some(want.clone()), Some(want)], "{from}");
    }
}

/// The old lifetime isn't declared in the `impl` any more, and the new one
/// can't be declared again inside it. Git merges these clean.
#[test]
fn new_code_with_the_old_or_the_new_lifetime_conflicts() {
    for added in [
        "    fn index(&self) -> &'cfg Index {\n        self.index.get()\n    }\n\n",
        "    fn first<'gctx>(&self, a: &'gctx str) -> &'gctx str {\n        a\n    }\n\n",
        // A copy of a line that base has already.
        "    fn again(\n        &self,\n    ) -> Source<'cfg> {\n        todo!()\n    }\n\n",
    ] {
        let theirs = edit(BASE, "    fn query(", &format!("{added}    fn query("));
        assert_eq!(merge(BASE, &renamed(BASE), &theirs), [None, None], "{added}");
    }
}

#[test]
fn edits_that_clash_with_the_rename_still_conflict() {
    let ours = renamed(BASE);
    for (from, to) in [
        // A line that the rename changed too.
        ("self.config.path()", "self.config.root()"),
        ("Index::new(config)", "Index::open(config)"),
        // Another name for the lifetime.
        ("impl<'cfg> Source<'cfg>", "impl<'c> Source<'c>"),
    ] {
        let theirs = edit(BASE, from, to);
        assert_eq!(merge(BASE, &ours, &theirs), [None, None], "{from}");
    }
    // One side deletes the method that the other edits.
    let start = ours.find("    fn query(").unwrap();
    let end = start + ours[start..].find("\n}\n").unwrap() + 1;
    let deleted = format!("{}{}", &ours[..start], &ours[end..]);
    let theirs = edit(BASE, "Kind::Fuzzy", "Kind::Exact");
    assert_eq!(merge(BASE, &deleted, &theirs), [None, None]);
}

/// Names that say which of two `impl`s is meant: an edit never lands in the
/// other one.
#[test]
fn impls_that_only_their_lifetimes_tell_apart_are_not_taken_for_each_other() {
    let base = "\
struct P<'a, 'b>(&'a str, &'b str);

impl<'a> P<'a, 'static> {
    fn one(&self) -> u8 {
        1
    }
}

impl<'b> P<'static, 'b> {
    fn two(&self) -> u8 {
        2
    }
}
";
    // Ours drops the first `impl` and renames the second's lifetime to `'a`.
    let first = base.find("impl<'a>").unwrap()..base.find("impl<'b>").unwrap();
    let mut ours = base.to_owned();
    ours.replace_range(first, "");
    let ours = ours.replace("impl<'b> P<'static, 'b>", "impl<'a> P<'static, 'a>");
    let theirs = edit(base, "        1\n", "        10\n");
    assert_eq!(merge(base, &ours, &theirs), [None, None]);
    let theirs = edit(base, "        2\n", "        20\n");
    let want = ours.replace("        2\n", "        20\n");
    assert_eq!(merge(base, &ours, &theirs), [Some(want.clone()), Some(want)]);
}
