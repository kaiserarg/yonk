//! Bead yonk-1lp83.153: one side makes a method of a TypeScript class `private`
//! or `protected`, the other calls it on a `const k = new K()`, or on a `k: a.K`
//! where `a` is an `import * as a`. Every case checks git's own merged text,
//! with the narrowing side on either side.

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
        "yonk-visibility-receivers-{}-{}",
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

const SPACE: &str = "import * as a from './k';\n";
const NEW_USE: &str = "\nexport function g() {\n  const k = new K();\n  return k.run();\n}\n";
const SPACE_USE: &str = "\nexport function g(k: a.K) {\n  return k.run();\n}\n";

/// `k.ts` with `run` narrowed, and `b.ts` that starts with `head` and gets
/// `added`.
fn with_head(modifier: &str, head: &'static str, added: &str) -> [File; 2] {
    [home(modifier), user("b.ts", head, added)]
}

/// Both forms, each as the head of `b.ts` and the use.
const FORMS: [(&str, &str); 2] = [(IMPORT, NEW_USE), (SPACE, SPACE_USE)];

/// The bead's two cases word for word.
#[test]
fn the_cases_of_the_bead_are_reported() {
    let new_head = "import { K } from './k';\n\nexport function f(_k: K) {}\n";
    let space_head = "import * as a from './k';\n\nexport function f(_k: a.K) {}\n";
    for (head, added) in [(new_head, NEW_USE), (space_head, SPACE_USE)] {
        let files = [
            File {
                path: "k.ts",
                base: PUBLIC.to_string(),
                narrowing: narrowed("private"),
                using: PUBLIC.to_string(),
            },
            File {
                path: "u.ts",
                base: head.to_string(),
                narrowing: head.to_string(),
                using: format!("{head}{added}"),
            },
        ];
        assert_reported(&files, "u.ts", "K.run", "private", "call");
    }
}

#[test]
fn a_constructed_receiver_is_reported() {
    for modifier in ["private", "protected"] {
        for (head, added) in [
            (IMPORT, NEW_USE),
            (IMPORT, "\nconst k = new K();\nk.run();\n"),
            (IMPORT, "\nexport const k = new K(1, two);\nk.run();\n"),
            (IMPORT, "\nconst k = new K<string>();\nk.run();\n"),
            ("import { K as L } from './k';\n", "\nconst k = new L();\nk.run();\n"),
        ] {
            assert_reported(&with_head(modifier, head, added), "b.ts", "K.run", modifier, "call");
        }
        let file = declares("k.ts", PUBLIC, &narrowed(modifier), NEW_USE);
        assert_reported(&[file], "k.ts", "K.run", modifier, "call");
    }
    // No subclass can make a private member public, so `K` may be narrowed.
    let added = "\nlog(K);\nconst k = new K();\nk.run();\n";
    let files = with_head("private", IMPORT, added);
    assert_reported(&files, "b.ts", "K.run", "private", "call");
}

#[test]
fn a_receiver_typed_through_a_namespace_is_reported() {
    for modifier in ["private", "protected"] {
        for (head, added) in [
            (SPACE, SPACE_USE),
            (SPACE, "\nexport const f = (k: a.K<string>) => k.run();\n"),
            (SPACE, "\nconst k: a.K = make();\nk.run();\n"),
            // Another class of that name in the file is not `a.K`.
            (SPACE, "\nclass K {}\nexport const f = (k: a.K) => k.run();\n"),
            ("import type * as a from './k';\n", SPACE_USE),
            ("import { K } from './k';\nimport * as a from './k';\n", SPACE_USE),
            ("import { K } from './k';\nimport * as a from './k';\n", NEW_USE),
        ] {
            assert_reported(&with_head(modifier, head, added), "b.ts", "K.run", modifier, "call");
        }
    }
}

#[test]
fn a_receiver_that_is_assigned_again_is_silent() {
    for (head, added) in [
        (IMPORT, "\nlet k = new K();\nk = other();\nk.run();\n"),
        (IMPORT, "\nvar k = new K();\nk = other();\nk.run();\n"),
        (SPACE, "\nexport function g(k: a.K) {\n  k = other();\n  return k.run();\n}\n"),
        (SPACE, "\nlet k: a.K = make();\nk = other();\nk.run();\n"),
    ] {
        assert_silent(added, &with_head("private", head, added));
    }
}

#[test]
fn a_name_that_may_be_shadowed_is_silent() {
    for (head, added) in [
        (IMPORT, "\nexport function g(K: any) {\n  const k = new K();\n  return k.run();\n}\n"),
        (IMPORT, "\nexport function g() {\n  const K = J;\n  const k = new K();\n  k.run();\n}\n"),
        (IMPORT, "\ntry {\n} catch (K) {\n  const k = new K();\n  k.run();\n}\n"),
        (IMPORT, "\nfunction g() {\n  class K {\n    run() {}\n  }\n  const k = new K();\n  k.run();\n}\n"),
        (IMPORT, "\nexport function g<K>() {\n  const k = new K();\n  return k.run();\n}\n"),
        (IMPORT, "\nconst k = new K();\nexport const f = (k: Other) => k.run();\n"),
        (IMPORT, "\nconst k = new K();\nfunction g() {\n  const k = one();\n  k.run();\n}\n"),
        (SPACE, "\nexport function g(k: a.K) {\n  {\n    const k = one();\n    k.run();\n  }\n}\n"),
        (
            SPACE,
            "\nnamespace N {\n  namespace a {\n    export class K {\n      run() {}\n    }\n  }\n  \
             export function g(k: a.K) {\n    return k.run();\n  }\n}\n",
        ),
    ] {
        assert_silent(added, &with_head("private", head, added));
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
    let added = "\n  make() {\n    const k = new K();\n    return k.run();\n  }\n";
    for modifier in ["private ", "protected "] {
        let file = File {
            path: "k.ts",
            base: class("", ""),
            narrowing: class(modifier, ""),
            using: class("", added),
        };
        assert_silent(modifier, &[file]);
    }
    for (head, added) in [
        (
            IMPORT,
            "\nclass S extends K {\n  go() {\n    const k = new K();\n    return k.run();\n  }\n}\n",
        ),
        (SPACE, "\nclass S extends a.K {\n  go(k: a.K) {\n    return k.run();\n  }\n}\n"),
    ] {
        assert_silent(added, &with_head("protected", head, added));
    }
}

/// In a type guard `new K()` may make a subclass, where the member is public.
#[test]
fn a_protected_member_of_a_class_that_may_be_narrowed_is_silent() {
    let guard = "import { K, isS } from './k';\n";
    for (head, added) in [
        (guard, "\nexport function g() {\n  if (isS(K)) {\n    const k = new K();\n    return k.run();\n  }\n  return 0;\n}\n"),
        (guard, "\nexport function g() {\n  if (K === S) {\n    const k = new K();\n    k.run();\n  }\n}\n"),
        (guard, "\nexport function g() {\n  if (K.isS()) {\n    const k = new K();\n    k.run();\n  }\n}\n"),
        (IMPORT, "\nlog(K);\nconst k = new K();\nk.run();\n"),
    ] {
        assert_silent(added, &with_head("protected", head, added));
    }
}

/// `namespace N.a` puts an `a` in `N`, also for other declarations of `N`.
#[test]
fn a_dotted_namespace_that_may_shadow_is_silent() {
    let body = "{\n  export class K {\n    run() {}\n  }\n}\n";
    let using = "namespace N {\n  export function g(k: a.K) {\n    return k.run();\n  }\n}\n";
    for modifier in ["private", "protected"] {
        for name in ["N.a", "N.a.b", "M.N.a"] {
            let added = format!("\nnamespace {name} {body}{using}");
            assert_silent(&added, &with_head(modifier, SPACE, &added));
        }
        // It may shadow the class too.
        let added = format!("\nnamespace N.K {{\n  export type J = 1;\n}}\n{NEW_USE}");
        assert_silent(&added, &with_head(modifier, IMPORT, &added));
        // A dotted name that is no declaration shadows nothing.
        let added = format!("\nnamespace N.b {body}\nx.a.y();\n{SPACE_USE}");
        let files = with_head(modifier, SPACE, &added);
        assert_reported(&files, "b.ts", "K.run", modifier, "call");
    }
}

#[test]
fn an_unclear_receiver_is_silent() {
    for (head, added) in [
        (IMPORT, "\nconst k: any = new K();\nk.run();\n"),
        (IMPORT, "\nexport const f = (k = new K()) => k.run();\n"),
        (IMPORT, "\nconst k = new K() as any;\nk.run();\n"),
        (IMPORT, "\nconst k = new K.J();\nk.run();\n"),
        (IMPORT, "\nnew K().run();\n"),
        (IMPORT, "\n// @ts-expect-error\nconst k = new K();\nk.run();\n"),
        ("import type { K } from './k';\n", NEW_USE),
        ("import { type K } from './k';\n", NEW_USE),
        (SPACE, "\nconst k = new a.K();\nk.run();\n"),
        (SPACE, "\nexport const f = (k: a.b.K) => k.run();\n"),
        (SPACE, "\nexport const f = (k: a.J) => k.run();\n"),
        (SPACE, "\nexport const f = (k: b.K) => k.run();\n"),
        (SPACE, "\nexport const f = (k: a.K | null) => k.run();\n"),
        (SPACE, "\n// @ts-expect-error\nexport const f = (k: a.K) => k.run();\n"),
        ("import * as a from './other';\n", SPACE_USE),
        ("import * as a from 'k';\n", SPACE_USE),
        ("import * as a from './k';\nimport * as b from './k';\n", SPACE_USE),
    ] {
        assert_silent(added, &with_head("private", head, added));
    }
    for (head, added) in [
        (IMPORT, "\nconst k = new K();\nisS(k) && k.run();\n"),
        (SPACE, "\nexport const f = (k: a.K) => isS(k) && k.run();\n"),
    ] {
        assert_silent(added, &with_head("protected", head, added));
    }
}

#[test]
fn an_import_in_doubt_is_silent() {
    for (head, added) in FORMS {
        let hidden = PUBLIC.replace("export ", "");
        let after = hidden.replace("run()", "private run()");
        let files = [declares("k.ts", &hidden, &after, ""), user("b.ts", head, added)];
        assert_silent("not exported", &files);

        let [k, b] = with_head("private", head, added);
        assert_silent("two files fit", &[k, declares("k/index.ts", PUBLIC, PUBLIC, ""), b]);

        let through: &'static str = if head == SPACE {
            "import * as a from './barrel';\n"
        } else {
            "import { K } from './barrel';\n"
        };
        let barrel = "export * from './k';\n";
        let files = [
            home("private"),
            declares("barrel.ts", barrel, barrel, ""),
            user("b.ts", through, added),
        ];
        assert_silent("a barrel", &files);
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_silent() {
    for (head, added) in FORMS {
        // Both changes on one side.
        let mut files = with_head("private", head, added);
        let [_, b] = &mut files;
        std::mem::swap(&mut b.narrowing, &mut b.using);
        assert_silent("one side", &files);

        // The narrowing side already has such a use in another file.
        let mut c = user("c.ts", head, added);
        std::mem::swap(&mut c.narrowing, &mut c.using);
        let [k, b] = with_head("private", head, added);
        assert_silent("broken on the narrowing side", &[k, b, c]);

        // The use is in base; the other side only adds the word.
        let old = format!("{head}{added}");
        let files = [home("private"), declares("b.ts", &old, &old, "\nrun();\n")];
        assert_silent("the use is old", &files);

        // The member was not public in base.
        for before in ["private", "protected"] {
            let after = narrowed("private").replace("return 1", "return 2");
            let files = [
                declares("k.ts", &narrowed(before), &after, ""),
                user("b.ts", head, added),
            ];
            assert_silent(before, &files);
        }
    }
}
