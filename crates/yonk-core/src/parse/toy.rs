//! A toy language pack, registered only in test builds. It proves that a new
//! language plugs in through [`LanguagePack`] and one registry line, with no
//! other core edit: detection, parsing, entity merge, line fallback, the
//! semantic checks and stats all pick it up.
//!
//! "Toy" is a Starlark-like config language: Python syntax (so it borrows
//! the Python grammar, no new dependency), files named `*.toy` or exactly
//! `TOYBUILD` / `TOYBUILD.py` (like Bazel's `BUILD`) or `Toyfile`,
//! `Toyfile.*`, `*.Toyfile` (like Docker's file names), top-level `def`s and
//! assignments as entities, no classes.

use super::{field_text, leading_start, named_children, Item, LanguagePack};
use crate::EntityKind;
use tree_sitter::Node;

pub(super) const PACKS: &[&dyn LanguagePack] = &[&Toy];

struct Toy;

impl LanguagePack for Toy {
    fn name(&self) -> &'static str {
        "toy"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["toy"]
    }
    /// `TOYBUILD.py` checks that a file name beats its extension;
    /// `Toyfile.*` and `*.Toyfile` are globs, like `Dockerfile.*`.
    fn filenames(&self) -> &'static [&'static str] {
        &["TOYBUILD", "TOYBUILD.py", "Toyfile", "Toyfile.*", "*.Toyfile"]
    }
    fn grammar(&self) -> tree_sitter::Language {
        tree_sitter_python::LANGUAGE.into()
    }
    fn collect(&self, root: Node, src: &str, items: &mut Vec<Item>) {
        let children = named_children(root);
        for (i, node) in children.iter().enumerate() {
            let name = match node.kind() {
                "function_definition" => field_text(*node, "name", src).map(|n| (EntityKind::Function, n)),
                "expression_statement" => node
                    .named_child(0)
                    .filter(|a| a.kind() == "assignment")
                    .and_then(|a| a.child_by_field_name("left"))
                    .filter(|l| l.kind() == "identifier")
                    .map(|l| (EntityKind::Constant, &src[l.byte_range()])),
                _ => None,
            };
            if let Some((kind, name)) = name {
                items.push(Item {
                    kind,
                    name: name.to_string(),
                    start: leading_start(&children, i, src),
                    end: node.end_byte(),
                });
            }
        }
    }
    fn nests_members(&self) -> bool {
        false
    }
    /// `_` is a throwaway name, assigned as often as you like.
    fn may_repeat(&self, name: &str) -> bool {
        name == "_"
    }
    /// Toy rules are short and look alike: only an unchanged body under a
    /// new name counts as a rename.
    fn match_options(&self) -> crate::matching::MatchOptions {
        crate::matching::MatchOptions {
            rename_threshold: 1.0,
            ..Default::default()
        }
    }
    /// Comment-only lines don't count when scoring a rename, so a rule
    /// renamed with its doc comment reworded still pairs with its old self.
    fn normalize_body<'a>(&self, body: &'a str) -> std::borrow::Cow<'a, str> {
        if !body.lines().any(|l| l.trim_start().starts_with('#')) {
            return std::borrow::Cow::Borrowed(body);
        }
        let kept: Vec<&str> = body
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .collect();
        std::borrow::Cow::Owned(kept.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::super::conformance::{
        assert_conflicts, assert_entity_merge, assert_rejects, assert_tiles, named,
    };
    use crate::checks::{check, FindingKind};
    use crate::line::{merge_lines, Labels};
    use crate::stats::language_name;
    use crate::EntityKind::{Constant, Function};
    use crate::Language;
    use std::path::Path;

    fn toy() -> Language {
        Language::from_name("toy").expect("the toy pack is registered in test builds")
    }

    const SAMPLE: &str = "\
load = 1

# Build rule.
def rule(ctx):
    return ctx.name

class NotAnEntity:
    pass

def helper():
    pass
";

    #[test]
    fn detected_by_extension_or_file_name() {
        let cases: &[(&str, Option<Language>)] = &[
            ("BUILD.toy", Some(toy())),
            ("a/b/rules.TOY", Some(toy())),
            ("rules.py", Some(Language::Python)),
            ("toy", None),
            // Exact file names, with or without a directory.
            ("TOYBUILD", Some(toy())),
            ("a/b/TOYBUILD", Some(toy())),
            // A listed file name wins over its extension.
            ("TOYBUILD.py", Some(toy())),
            ("pkg/TOYBUILD.py", Some(toy())),
            // File names match exactly: case, prefixes and suffixes count.
            ("toybuild", None),
            ("Toybuild.py", Some(Language::Python)),
            ("TOYBUILD.bak", None),
            ("MYTOYBUILD", None),
            // Only the last component is a file name, not a directory.
            ("TOYBUILD/rules.py", Some(Language::Python)),
            ("TOYBUILD/README", None),
            // Globs: `Toyfile.*` and `*.Toyfile`, `*` being one or more
            // characters; a glob also wins over the extension.
            ("Toyfile", Some(toy())),
            ("Toyfile.dev", Some(toy())),
            ("ci/Toyfile.prod.py", Some(toy())),
            ("api.Toyfile", Some(toy())),
            ("a/b/web.Toyfile", Some(toy())),
            ("Toyfile.", None),
            (".Toyfile", None),
            ("toyfile.dev", None),
            ("x.toyfile", None),
            ("MyToyfile", None),
            ("Toyfile.d/rules.py", Some(Language::Python)),
        ];
        for (path, want) in cases {
            assert_eq!(Language::from_path(Path::new(path)), *want, "{path}");
        }
        assert_eq!(toy().name(), "toy");
        assert_eq!(language_name(Some(toy())), "toy");
        assert!(Language::all().any(|l| l == toy()));
    }

    #[test]
    fn parses_into_entities_that_tile() {
        for src in ["", "x = 1", "def f():\n    pass\r\n", SAMPLE] {
            assert_tiles(toy(), src);
        }
        let want = [
            (Constant, "load"),
            (Function, "rule"),
            (Function, "helper"),
        ];
        let want: Vec<_> = want.iter().map(|(k, n)| (*k, n.to_string())).collect();
        assert_eq!(named(toy(), SAMPLE), want);
        // The comment above `rule` belongs to it.
        let rule = assert_tiles(toy(), SAMPLE)
            .into_iter()
            .find(|e| e.name == "rule")
            .expect("rule");
        assert!(SAMPLE[rule.span].starts_with("# Build rule.\n"));
    }

    #[test]
    fn syntax_errors_fall_back_to_lines() {
        assert_rejects(toy(), "def f(:\n    pass\n");
        let base = "def f():\n    return 1\n";
        let ours = "def f(:\n    return 1\n";
        let theirs = "def f():\n    return 1\n\ndef g():\n    pass\n";
        let r = crate::merge::merge_files_report(
            Path::new("a.toy"),
            base,
            ours,
            theirs,
            &crate::MergeOptions::default(),
        )
        .expect("merge");
        assert_eq!(
            r.strategy,
            crate::merge::MergeStrategy::Line(crate::merge::FallbackReason::ParseError)
        );
    }

    #[test]
    fn parallel_additions_merge_where_lines_conflict() {
        let base = "def a():\n    return 1\n";
        let ours = "def a():\n    return 1\n\ndef b():\n    return 2\n";
        let theirs = "def a():\n    return 1\n\ndef c():\n    return 3\n";
        // A line merge sees both sides append at the same place.
        assert!(!merge_lines(base, ours, theirs, &Labels::default()).is_clean());
        let want = "def a():\n    return 1\n\ndef b():\n    return 2\n\ndef c():\n    return 3\n";
        assert_entity_merge("x.toy", base, ours, theirs, want);
        // Edits to different definitions merge too.
        let base = "x = 1\n\ndef f():\n    return x\n";
        let ours = "x = 2\n\ndef f():\n    return x\n";
        let theirs = "x = 1\n\ndef f():\n    return x + 1\n";
        assert_entity_merge("x.toy", base, ours, theirs, "x = 2\n\ndef f():\n    return x + 1\n");
    }

    #[test]
    fn both_sides_editing_one_definition_conflicts() {
        let base = "def f():\n    return 1\n";
        let ours = "def f():\n    return 2\n";
        let theirs = "def f():\n    return 3\n";
        assert_conflicts("x.toy", base, ours, theirs);
        // Same for a file found by name, not extension.
        assert_conflicts("pkg/TOYBUILD", base, ours, theirs);
        assert_conflicts("Toyfile.dev", base, ours, theirs);
    }

    /// A file detected by its name merges entity by entity, like one
    /// detected by its extension.
    #[test]
    fn files_found_by_name_merge_by_entity() {
        let base = "def a():\n    return 1\n";
        let ours = "def a():\n    return 1\n\ndef b():\n    return 2\n";
        let theirs = "def a():\n    return 1\n\ndef c():\n    return 3\n";
        assert!(!merge_lines(base, ours, theirs, &Labels::default()).is_clean());
        let want = "def a():\n    return 1\n\ndef b():\n    return 2\n\ndef c():\n    return 3\n";
        for path in [
            "TOYBUILD",
            "pkg/TOYBUILD",
            "TOYBUILD.py",
            "Toyfile.dev",
            "ci/api.Toyfile",
        ] {
            assert_entity_merge(path, base, ours, theirs, want);
        }
    }

    #[test]
    fn rename_threshold_comes_from_the_pack() {
        use crate::matching::{match_entities_with, Change, MatchOptions, Sources};
        use crate::parse::parse_entities;
        let base = "def f(x):\n    a = x + 1\n    b = a * 2\n    c = b - 1\n    d = c * c\n    return d\n";
        // Renamed with one line edited: about 0.9 similar.
        let edited = base.replace("def f(", "def k(").replace("a * 2", "a * 3");
        // Renamed with the body untouched.
        let same = base.replace("def f(", "def k(");
        let change = |lang: Language, ours: &str| {
            let b = parse_entities(lang, base).expect("base parses");
            let o = parse_entities(lang, ours).expect("ours parses");
            let src = Sources { base, ours, theirs: base };
            let opts = MatchOptions::for_language(lang);
            match_entities_with(&b, &o, &b, src, &opts)
                .into_iter()
                .find(|c| c.name == "k")
                .expect("k is matched")
                .ours
                .change
        };
        assert_eq!(MatchOptions::for_language(toy()).rename_threshold, 1.0);
        // Python keeps the default threshold and sees the edited rename.
        assert!(matches!(change(Language::Python, &edited), Change::Renamed { .. }));
        // The toy pack's strict threshold does not, but still sees a pure rename.
        assert_eq!(change(toy(), &edited), Change::Added);
        assert!(matches!(change(toy(), &same), Change::Renamed { .. }));
    }

    #[test]
    fn strict_rename_threshold_reaches_the_merge() {
        let base = "def f(x):\n    a = x + 1\n    b = a * 2\n    c = b - 1\n    d = c * c\n    return d\n";
        // Ours renames `f` and edits a line; theirs edits another line of `f`.
        let ours = base.replace("def f(", "def k(").replace("a * 2", "a * 3");
        let theirs = base.replace("return d", "return d + 1");
        let py = crate::merge::merge_files(Path::new("x.py"), base, &ours, &theirs, &crate::MergeOptions::default());
        let toy = crate::merge::merge_files(Path::new("x.toy"), base, &ours, &theirs, &crate::MergeOptions::default());
        // Python pairs `k` with `f` and merges both edits.
        let want = ours.replace("return d", "return d + 1");
        assert_eq!(py.expect("merge"), crate::MergeOutcome::Clean(want));
        // Toy sees a delete of `f` against theirs' edit of it: a conflict,
        // never a silent clean merge.
        assert!(
            matches!(toy.expect("merge"), crate::MergeOutcome::Conflict { .. }),
            "the toy threshold must stop the rename pairing"
        );
    }

    #[test]
    fn checks_use_the_pack_heuristics() {
        let dups = |base: &str, ours: &str, theirs: &str, merged: &str| {
            check(toy(), base, ours, theirs, merged)
                .into_iter()
                .filter(|f| f.kind == FindingKind::DuplicateDefinition)
                .map(|f| f.symbol)
                .collect::<Vec<_>>()
        };
        let base = "x = 0\n";
        // Both sides add `y`, differently: flagged.
        let got = dups(base, "x = 0\ny = 1\n", "x = 0\ny = 2\n", "x = 0\ny = 1\ny = 2\n");
        assert_eq!(got, ["y"]);
        // `_` may repeat: not flagged.
        let got = dups(base, "x = 0\n_ = 1\n", "x = 0\n_ = 2\n", "x = 0\n_ = 1\n_ = 2\n");
        assert!(got.is_empty(), "{got:?}");
    }

    const COMMENTED: &str = "# Build the rule.\ndef f(x):\n    a = x + 1\n    return a\n";

    fn ours_change(opts: &crate::matching::MatchOptions, base: &str, ours: &str, name: &str) -> crate::matching::Change {
        use crate::matching::{match_entities_with, Sources};
        use crate::parse::parse_entities;
        let b = parse_entities(toy(), base).expect("base parses");
        let o = parse_entities(toy(), ours).expect("ours parses");
        let src = Sources { base, ours, theirs: base };
        match_entities_with(&b, &o, &b, src, opts)
            .into_iter()
            .find(|c| c.name == name)
            .expect("matched")
            .ours
            .change
    }

    #[test]
    fn body_normalisation_ignores_comment_lines_when_matching_renames() {
        use crate::matching::{Change, MatchOptions};
        let ours = COMMENTED.replace("def f(", "def k(").replace("Build the rule.", "Builds it.");
        let pack = MatchOptions::for_language(toy());
        assert_eq!(pack.normalize_with, Some(toy()));
        // With the pack's normaliser the reworded comment doesn't count,
        // so the strict threshold still sees a rename.
        assert!(matches!(ours_change(&pack, COMMENTED, &ours, "k"), Change::Renamed { .. }));
        // Without it, the same strict threshold sees an addition.
        let raw = MatchOptions { normalize_with: None, ..pack };
        assert_eq!(ours_change(&raw, COMMENTED, &ours, "k"), Change::Added);
        // A code edit still counts.
        let code = ours.replace("x + 1", "x + 2");
        assert_eq!(ours_change(&pack, COMMENTED, &code, "k"), Change::Added);
    }

    #[test]
    fn body_normalisation_never_hides_a_comment_edit() {
        use crate::matching::{Change, MatchOptions};
        let ours = COMMENTED.replace("Build the rule.", "Builds it.");
        let pack = MatchOptions::for_language(toy());
        // A comment-only edit under the same name is still a modification.
        assert_eq!(ours_change(&pack, COMMENTED, &ours, "f"), Change::Modified);
        // Two different comment edits still conflict.
        let theirs = COMMENTED.replace("Build the rule.", "Make the rule.");
        assert_conflicts("x.toy", COMMENTED, &ours, &theirs);
        // One side's comment edit lands in the merge next to the other's code edit.
        let theirs = COMMENTED.replace("return a", "return a * 2");
        let want = ours.replace("return a", "return a * 2");
        assert_entity_merge("x.toy", COMMENTED, &ours, &theirs, &want);
    }

    #[test]
    fn normalised_renames_merge_with_the_real_text() {
        // Ours renames `f` and rewords its comment; theirs edits its code.
        let ours = COMMENTED.replace("def f(", "def k(").replace("Build the rule.", "Builds it.");
        let theirs = COMMENTED.replace("return a", "return a * 2");
        let got = crate::merge::merge_files(
            Path::new("x.toy"),
            COMMENTED,
            &ours,
            &theirs,
            &crate::MergeOptions::default(),
        )
        .expect("merge");
        // The output keeps ours' reworded comment: normalisation only paired the entities.
        let want = ours.replace("return a", "return a * 2");
        assert_eq!(got, crate::MergeOutcome::Clean(want));
    }

    #[test]
    fn blank_normalisation_falls_back_to_the_body() {
        use crate::matching::MatchOptions;
        let pack = MatchOptions::for_language(toy());
        assert_eq!(pack.normalize_body("# only a comment\n"), "# only a comment\n");
        assert_eq!(pack.normalize_body("# c\nx = 1\n"), "x = 1");
        // Built-in packs and no language leave bodies untouched.
        for opts in [MatchOptions::for_language(Language::Python), MatchOptions::default()] {
            assert!(matches!(opts.normalize_body("# c\nx = 1\n"), std::borrow::Cow::Borrowed("# c\nx = 1\n")));
        }
    }
}
