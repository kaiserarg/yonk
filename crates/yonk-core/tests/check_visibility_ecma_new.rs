//! Bead yonk-1lp83.230: one side makes a method of a TypeScript class `private`
//! or `protected`, the other uses it directly on `new K(..)`. Every case checks
//! git's own merged text, with the narrowing side on either side.

use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// Keeps the two sides' hunks apart.
const PADS: &str = "
function pad1() {
  one();
  two();
}

function pad2() {
  three();
}
";

const PUBLIC: &str = "export class K {\n  run() {\n    return 1;\n  }\n}\n";
const IMPORT: &str = "import { K } from \"./k\";\n";

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-visibility-new-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&dir).unwrap();
    for (name, text) in [("base", base), ("ours", ours), ("theirs", theirs)] {
        fs::write(dir.join(name), text).unwrap();
    }
    let output = Command::new("git")
        .current_dir(&dir)
        .args(["merge-file", "-p", "ours", "base", "theirs"])
        .output()
        .unwrap();
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(output.status.code(), Some(0), "git conflicts:\n{base}");
    String::from_utf8(output.stdout).unwrap()
}

/// One file: base, the side that narrows the member, the side that uses it.
struct File {
    path: &'static str,
    base: String,
    narrowing: String,
    using: String,
}

/// The file with the class: `before` becomes `after` on one side, the other
/// appends `added`.
fn declares(path: &'static str, before: &str, after: &str, added: &str) -> File {
    File {
        path,
        base: format!("{before}{PADS}"),
        narrowing: format!("{after}{PADS}"),
        using: format!("{before}{PADS}{added}"),
    }
}

/// A file that starts with `head`, to which only the using side adds `added`.
fn user(path: &'static str, head: &str, added: &str) -> File {
    declares(path, head, head, added)
}

/// [`PUBLIC`] with `run` narrowed by `modifier`.
fn narrowed(modifier: &str) -> String {
    PUBLIC.replace("run()", &format!("{modifier} run()"))
}

fn home(modifier: &str) -> File {
    declares("k.ts", PUBLIC, &narrowed(modifier), "")
}

impl File {
    /// ours, theirs and git's merge, with `side` the one that narrows.
    fn sides(&self, side: MergeSide) -> (&str, &str, String) {
        let (ours, theirs) = match side {
            MergeSide::Ours => (&self.narrowing, &self.using),
            MergeSide::Theirs => (&self.using, &self.narrowing),
        };
        (ours, theirs, git_merge(&self.base, ours, theirs))
    }
}

fn check_files(what: &str, files: &[File], side: MergeSide) -> Vec<Finding> {
    let sides: Vec<_> = files.iter().map(|f| f.sides(side)).collect();
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(&sides)
        .map(|(f, (ours, theirs, merged))| FileVersions {
            path: f.path,
            base: &f.base,
            ours,
            theirs,
            merged,
        })
        .collect();
    for v in &versions {
        let grammar = if v.path.ends_with(".tsx") {
            tree_sitter_typescript::LANGUAGE_TSX
        } else {
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT
        };
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&grammar.into()).unwrap();
        for text in [v.base, v.ours, v.theirs, v.merged] {
            let tree = parser.parse(text, None).unwrap();
            assert!(!tree.root_node().has_error(), "{what}:\n{text}");
        }
    }
    check_merge(&versions)
}

fn names(side: MergeSide) -> (&'static str, &'static str) {
    match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    }
}

/// Exactly one finding, in the file at `path`, in both orders.
fn assert_reported(files: &[File], path: &str, symbol: &str, keyword: &str, what: &str) {
    let case = files.last().map_or("", |f| f.using.as_str());
    for side in SIDES {
        let found = check_files(case, files, side);
        assert_eq!(found.len(), 1, "{case} ({side:?}): {found:?}");
        let f = &found[0];
        assert_eq!(f.kind, FindingKind::MissingField, "{case}");
        assert_eq!(f.symbol, symbol, "{case}");
        assert_eq!(f.side, Some(side), "{case}");
        assert_eq!(f.path.as_deref(), Some(path), "{case}");
        let (x, y) = names(side);
        assert_eq!(
            f.message,
            format!("{x} made `{symbol}` {keyword}, but {y} added a {what} of it in `{path}`")
        );
    }
}

fn assert_silent(what: &str, files: &[File]) {
    for side in SIDES {
        let found = check_files(what, files, side);
        assert!(found.is_empty(), "{what} ({side:?}): {found:?}");
    }
}

const USE: &str = "\nnew K().run();\n";
const MODIFIERS: [&str; 2] = ["private", "protected"];

/// `k.ts` with `run` narrowed, and `b.ts` that starts with `head` and gets
/// `added`.
fn with_head(modifier: &str, head: &'static str, added: &str) -> [File; 2] {
    [home(modifier), user("b.ts", head, added)]
}

/// The bead's case word for word.
#[test]
fn the_case_of_the_bead_is_reported() {
    let base =
        "export class K {\n  run() {\n    return 1;\n  }\n  all() {\n    return this.run();\n  }\n}\n";
    let old = "export const u = 0;\n";
    let files = [
        File {
            path: "k.ts",
            base: base.to_string(),
            narrowing: base.replacen("run()", "private run()", 1),
            using: base.to_string(),
        },
        File {
            path: "u.ts",
            base: old.to_string(),
            narrowing: old.to_string(),
            using: "import { K } from './k.js';\nexport const u = new K().run();\n".to_string(),
        },
    ];
    assert_reported(&files, "u.ts", "K.run", "private", "call");
}

#[test]
fn a_use_on_a_new_object_is_reported() {
    for modifier in MODIFIERS {
        for (head, added, what) in [
            (IMPORT, USE, "call"),
            (IMPORT, "\nnew K(1, two).run();\n", "call"),
            (IMPORT, "\nnew K<string>().run();\n", "call"),
            (IMPORT, "\n(new K()).run();\n", "call"),
            (IMPORT, "\nnew K()?.run();\n", "call"),
            (IMPORT, "\nexport function g() {\n  return new K().run();\n}\n", "call"),
            (IMPORT, "\nexport const g = () => new K().run();\n", "call"),
            (IMPORT, "\nexport const f = new K().run;\n", "use"),
            ("import { K as L } from './k';\n", "\nnew L().run();\n", "call"),
        ] {
            assert_reported(&with_head(modifier, head, added), "b.ts", "K.run", modifier, what);
        }
        let file = declares("k.ts", PUBLIC, &narrowed(modifier), USE);
        assert_reported(&[file], "k.ts", "K.run", modifier, "call");
    }
}

/// The module takes a `!` around `new K()` for a doubt about narrowing, which
/// matters only for `protected`.
#[test]
fn a_non_null_new_object_is_reported_for_private() {
    let added = "\nnew K()!.run();\n";
    let files = with_head("private", IMPORT, added);
    assert_reported(&files, "b.ts", "K.run", "private", "call");
    assert_silent(added, &with_head("protected", IMPORT, added));
}

/// `log` may be a type guard, but no subclass can make a private member public.
#[test]
fn a_class_that_may_be_narrowed_matters_only_for_protected() {
    let added = "\nlog(K);\nnew K().run();\n";
    let files = with_head("private", IMPORT, added);
    assert_reported(&files, "b.ts", "K.run", "private", "call");
    for added in [added, "\nisS(K) && new K().run();\n"] {
        assert_silent(added, &with_head("protected", IMPORT, added));
    }
}

#[test]
fn a_use_inside_the_class_is_silent() {
    let class = |modifier: &str, added: &str| {
        format!(
            "export class K {{\n  {modifier}run() {{\n    return 1;\n  }}\n\n  \
             pad() {{\n    one();\n    two();\n  }}\n{added}}}\n"
        )
    };
    for modifier in ["private ", "protected "] {
        for added in [
            "\n  make() {\n    return new K().run();\n  }\n",
            "\n  make() {\n    return () => new K().run();\n  }\n",
        ] {
            let file = File {
                path: "k.ts",
                base: class("", ""),
                narrowing: class(modifier, ""),
                using: class("", added),
            };
            assert_silent(added, &[file]);
        }
    }
}

/// TypeScript lets a subclass, or a function whose `this` is one, use a
/// protected member.
#[test]
fn a_protected_use_that_may_be_allowed_is_silent() {
    for added in [
        "\nclass S extends K {\n  go() {\n    return new K().run();\n  }\n}\n",
        "\nexport const g = function () {\n  return new K().run();\n};\n",
    ] {
        assert_silent(added, &with_head("protected", IMPORT, added));
    }
}

#[test]
fn a_shadowed_class_is_silent() {
    for modifier in MODIFIERS {
        for added in [
            "\nexport function g(K: any) {\n  return new K().run();\n}\n",
            "\nexport function g() {\n  const K = J;\n  return new K().run();\n}\n",
            "\ntry {\n} catch (K) {\n  new K().run();\n}\n",
            "\nfunction g() {\n  class K {\n    run() {}\n  }\n  new K().run();\n}\n",
            "\nexport function g<K>() {\n  return new K().run();\n}\n",
        ] {
            assert_silent(added, &with_head(modifier, IMPORT, added));
        }
    }
}

#[test]
fn an_import_in_doubt_is_silent() {
    for modifier in MODIFIERS {
        for head in [
            "import { K } from '@/k';\n",
            "import { K } from 'k';\n",
            "import type { K } from './k';\n",
            "import { type K } from './k';\n",
        ] {
            assert_silent(head, &with_head(modifier, head, USE));
        }

        for barrel in ["export * from './k';\n", "export { K } from './k';\n"] {
            let files = [
                home(modifier),
                declares("barrel.ts", barrel, barrel, ""),
                user("b.ts", "import { K } from './barrel';\n", USE),
            ];
            assert_silent("a barrel", &files);
        }

        let default = PUBLIC.replace("export", "export default");
        let after = default.replace("run()", &format!("{modifier} run()"));
        let files = [
            declares("k.ts", &default, &after, ""),
            user("b.ts", "import K from './k';\n", USE),
        ];
        assert_silent("a default import", &files);

        let hidden = PUBLIC.replace("export ", "");
        let after = hidden.replace("run()", &format!("{modifier} run()"));
        let files = [declares("k.ts", &hidden, &after, ""), user("b.ts", IMPORT, USE)];
        assert_silent("not exported", &files);

        let [k, b] = with_head(modifier, IMPORT, USE);
        let index = declares("k/index.ts", PUBLIC, PUBLIC, "");
        assert_silent("two files fit", &[k, index, b]);
    }
}

#[test]
fn an_index_with_a_string_is_silent() {
    for modifier in MODIFIERS {
        let added = "\nnew K()['run']();\n";
        assert_silent(added, &with_head(modifier, IMPORT, added));
    }
}

#[test]
fn an_unclear_receiver_is_silent() {
    for modifier in MODIFIERS {
        for (head, added) in [
            (IMPORT, "\n(new K() as any).run();\n"),
            (IMPORT, "\nnew K.J().run();\n"),
            (IMPORT, "\n(new K).run();\n"),
            (IMPORT, "\n// @ts-expect-error\nnew K().run();\n"),
            (IMPORT, "\n@dec(new K().run())\nexport class J {}\n"),
            ("import * as a from './k';\n", "\nnew a.K().run();\n"),
        ] {
            assert_silent(added, &with_head(modifier, head, added));
        }
    }
}

/// `new K().run` is never the static `run`.
#[test]
fn a_narrowed_static_member_is_silent() {
    for modifier in MODIFIERS {
        let before = PUBLIC.replace("run()", "static run()");
        let after = before.replace("static", &format!("{modifier} static"));
        let files = [declares("k.ts", &before, &after, ""), user("b.ts", IMPORT, USE)];
        assert_silent(modifier, &files);
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_silent() {
    // Both changes on one side.
    let mut files = with_head("private", IMPORT, USE);
    let [_, b] = &mut files;
    std::mem::swap(&mut b.narrowing, &mut b.using);
    assert_silent("one side", &files);

    // The narrowing side already has such a use in another file.
    let mut c = user("c.ts", IMPORT, USE);
    std::mem::swap(&mut c.narrowing, &mut c.using);
    let [k, b] = with_head("private", IMPORT, USE);
    assert_silent("broken on the narrowing side", &[k, b, c]);

    // The use is in base; the other side only adds the word.
    let old = format!("{IMPORT}{USE}");
    let files = [home("private"), declares("b.ts", &old, &old, "\nrun();\n")];
    assert_silent("the use is old", &files);

    // The member was not public in base.
    for before in MODIFIERS {
        let after = narrowed("private").replace("return 1", "return 2");
        let files = [
            declares("k.ts", &narrowed(before), &after, ""),
            user("b.ts", IMPORT, USE),
        ];
        assert_silent(before, &files);
    }
}
