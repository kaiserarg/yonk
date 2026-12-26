//! Bead yonk-1lp83.368: one side makes a method of a TypeScript class `K`
//! `private` or `protected`, the other uses it on `new S(..)`, where `S extends
//! K`. Every case checks git's own merged text, with the narrowing side on
//! either side.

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
/// `S`, which inherits `run`.
const SUB: &str = "import { K } from \"./k\";\nexport class S extends K {}\n";
const IMPORT: &str = "import { S } from \"./s\";\n";

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-visibility-subclass-{}-{}",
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

const USE: &str = "\nnew S().run();\n";
const MODIFIERS: [&str; 2] = ["private", "protected"];

/// A file neither side changes, as `base`.
fn fixed(path: &'static str, base: &str) -> File {
    declares(path, base, base, "")
}

/// `k.ts` with `run` narrowed, `s.ts` with `sub`, and `b.ts` that starts with
/// `head` and gets `added`.
fn with_sub(modifier: &str, sub: &str, head: &str, added: &str) -> [File; 3] {
    [home(modifier), fixed("s.ts", sub), user("b.ts", head, added)]
}

/// `S` as in [`SUB`], with `body`.
fn sub_with(body: &str) -> String {
    SUB.replace("{}", &format!("{{\n  {body}\n}}"))
}

/// The bead's case word for word.
#[test]
fn the_case_of_the_bead_is_reported() {
    let base = "export class K { run() {} }\nexport class S extends K {}\n";
    let old = "export const z = 1;\n";
    let files = [
        File {
            path: "a.ts",
            base: base.to_string(),
            narrowing: base.replace("run()", "protected run()"),
            using: base.to_string(),
        },
        File {
            path: "b.ts",
            base: old.to_string(),
            narrowing: old.to_string(),
            using: format!("import {{ S }} from \"./a.js\";\nnew S().run();\n{old}"),
        },
    ];
    assert_reported(&files, "b.ts", "K.run", "protected", "call");
}

#[test]
fn a_use_on_a_new_subclass_object_is_reported() {
    for modifier in MODIFIERS {
        for (head, added, what) in [
            (IMPORT, USE, "call"),
            (IMPORT, "\nnew S(1).run();\n", "call"),
            (IMPORT, "\nconst s = new S();\ns.run();\n", "call"),
            (IMPORT, "\nexport const g = () => new S().run();\n", "call"),
            (IMPORT, "\nexport const f = new S().run;\n", "use"),
            ("import { S as T } from './s';\n", "\nnew T().run();\n", "call"),
        ] {
            let files = with_sub(modifier, SUB, head, added);
            assert_reported(&files, "b.ts", "K.run", modifier, what);
        }
    }
}

#[test]
fn a_subclass_that_inherits_the_member_is_reported() {
    for modifier in MODIFIERS {
        for sub in [
            sub_with("other() {}\n  #own = 1;\n  static make() {}\n  constructor(readonly a: number) {\n    super();\n  }"),
            sub_with("static {\n    go();\n  }"),
            SUB.replace("extends K", "extends K<string>"),
            SUB.replace("extends K", "extends K implements I"),
            "import { K as L } from './k';\nexport class S extends L {}\n".to_string(),
            "import { K } from './k';\nclass S extends K {}\nexport { S };\n".to_string(),
        ] {
            let files = with_sub(modifier, &sub, IMPORT, USE);
            assert_reported(&files, "b.ts", "K.run", modifier, "call");
        }
    }
}

#[test]
fn a_subclass_in_another_place_is_reported() {
    let class = "\nexport class S extends K {}\n";
    for modifier in MODIFIERS {
        // Beside `K`, used there or elsewhere.
        let before = format!("{PUBLIC}{class}");
        let after = format!("{}{class}", narrowed(modifier));
        let file = declares("k.ts", &before, &after, USE);
        assert_reported(&[file], "k.ts", "K.run", modifier, "call");
        let files = [
            declares("k.ts", &before, &after, ""),
            user("b.ts", "import { S } from './k';\n", USE),
        ];
        assert_reported(&files, "b.ts", "K.run", modifier, "call");

        // In the using file, old or added with the use.
        let import = "import { K } from './k';\n";
        let files = [home(modifier), user("b.ts", &format!("{import}{class}"), USE)];
        assert_reported(&files, "b.ts", "K.run", modifier, "call");
        let files = [home(modifier), user("b.ts", import, &format!("{class}{USE}"))];
        assert_reported(&files, "b.ts", "K.run", modifier, "call");

        // In a third file that the using side adds.
        let mut s = fixed("s.ts", "");
        s.base = String::new();
        s.narrowing = String::new();
        s.using = SUB.to_string();
        let files = [home(modifier), s, user("b.ts", IMPORT, USE)];
        assert_reported(&files, "b.ts", "K.run", modifier, "call");
    }
}

#[test]
fn both_classes_in_one_file_give_one_finding() {
    let head = format!("import {{ K }} from './k';\n{IMPORT}");
    for modifier in MODIFIERS {
        let files = with_sub(modifier, SUB, &head, "\nnew K().run();\nnew S().run();\n");
        assert_reported(&files, "b.ts", "K.run", modifier, "call");
    }
}

/// `log` may be a type guard, but no subclass can make a private member public.
#[test]
fn a_subclass_that_may_be_narrowed_matters_only_for_protected() {
    let added = "\nlog(S);\nnew S().run();\n";
    let files = with_sub("private", SUB, IMPORT, added);
    assert_reported(&files, "b.ts", "K.run", "private", "call");
    assert_silent(added, &with_sub("protected", SUB, IMPORT, added));
}

#[test]
fn a_subclass_that_declares_the_member_is_silent() {
    for modifier in MODIFIERS {
        for body in [
            "run() {}",
            "public run() {}",
            "run = () => 1;",
            "declare run: any;",
            "get run() {\n    return 1;\n  }",
            "static run() {}",
            "['run']() {}",
            "'run'() {}",
            "[name]() {}",
            "[key: string]: any;",
            "constructor(public run: any) {\n    super();\n  }",
        ] {
            let sub = sub_with(body);
            assert_silent(body, &with_sub(modifier, &sub, IMPORT, USE));

            // Only the narrowing side declares it.
            let files = [
                home(modifier),
                declares("s.ts", SUB, &sub, ""),
                user("b.ts", IMPORT, USE),
            ];
            assert_silent(body, &files);
        }
    }
}

#[test]
fn a_chain_is_silent() {
    for modifier in MODIFIERS {
        for sub in [
            // `M` is in a file the merge doesn't have.
            "import { K } from './k';\nimport { M } from './m';\nexport class S extends M {}\n",
            "import { K } from './k';\nclass M extends K {}\nexport class S extends M {}\n",
        ] {
            assert_silent(sub, &with_sub(modifier, sub, IMPORT, USE));
        }
        // `S` itself is in such a file.
        let files = [home(modifier), user("b.ts", IMPORT, USE)];
        assert_silent("no file with S", &files);
        // `K` is another file's.
        let sub = SUB.replace("./k", "./other");
        assert_silent("another K", &with_sub(modifier, &sub, IMPORT, USE));
    }
}

#[test]
fn a_use_inside_a_class_is_silent() {
    for modifier in MODIFIERS {
        let class = |narrowing: &str, k: &str, s: &str| {
            format!(
                "export class K {{\n  {narrowing}run() {{\n    return 1;\n  }}\n\n  \
                 pad() {{\n    one();\n    two();\n  }}\n{k}}}\n{PADS}\n\
                 export class S extends K {{\n  own() {{}}\n{s}}}\n"
            )
        };
        let make = "\n  make() {\n    return new S().run();\n  }\n";
        for (k, s) in [(make, ""), ("", make)] {
            let file = File {
                path: "k.ts",
                base: class("", "", ""),
                narrowing: class(&format!("{modifier} "), "", ""),
                using: class("", k, s),
            };
            assert_silent("in K or S", &[file]);
        }
        for added in [
            "\nexport class J {\n  go() {\n    return new S().run();\n  }\n}\n",
            "\nexport const J = class {\n  a = new S().run();\n};\n",
        ] {
            assert_silent(added, &with_sub(modifier, SUB, IMPORT, added));
        }
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_silent() {
    for modifier in MODIFIERS {
        // Both changes on one side.
        let mut files = with_sub(modifier, SUB, IMPORT, USE);
        let [_, _, b] = &mut files;
        std::mem::swap(&mut b.narrowing, &mut b.using);
        assert_silent("one side", &files);

        // The narrowing side already has such a use, on `S`, `K` or another
        // subclass.
        for (head, added) in [
            (IMPORT, USE),
            ("import { K } from './k';\n", "\nnew K().run();\n"),
            (
                "import { K } from './k';\nclass R extends K {}\n",
                "\nnew R().run();\n",
            ),
        ] {
            let mut c = user("c.ts", head, added);
            std::mem::swap(&mut c.narrowing, &mut c.using);
            let [k, s, b] = with_sub(modifier, SUB, IMPORT, USE);
            assert_silent(added, &[k, s, b, c]);
        }

        // The use is in base; the other side only adds the word.
        let old = format!("{IMPORT}{USE}");
        let files = [
            home(modifier),
            fixed("s.ts", SUB),
            declares("b.ts", &old, &old, "\nrun();\n"),
        ];
        assert_silent("the use is old", &files);

        // The member was not public in base.
        let after = narrowed("private").replace("return 1", "return 2");
        let files = [
            declares("k.ts", &narrowed(modifier), &after, ""),
            fixed("s.ts", SUB),
            user("b.ts", IMPORT, USE),
        ];
        assert_silent("not public in base", &files);
    }
}

#[test]
fn an_unclear_subclass_is_silent() {
    for modifier in MODIFIERS {
        for sub in [
            format!("{SUB}export interface S {{\n  run(): void;\n}}\n"),
            SUB.replace("extends K", "extends mixin(K)"),
            SUB.replace("export class", "export abstract class"),
            SUB.replace("export class", "class"),
            SUB.replace("export class", "export default class"),
            SUB.replace("import {", "import type {"),
            "import * as a from './k';\nimport { K } from './k';\nexport class S extends a.K {}\n"
                .to_string(),
        ] {
            assert_silent(&sub, &with_sub(modifier, &sub, IMPORT, USE));
        }

        let files = [
            home(modifier),
            fixed("s.ts", SUB),
            fixed("barrel.ts", "export * from './s';\n"),
            user("b.ts", "import { S } from './barrel';\n", USE),
        ];
        assert_silent("a barrel", &files);

        let before = PUBLIC.replace("run()", "static run()");
        let after = before.replace("static", &format!("{modifier} static"));
        for added in [USE, "\nS.run();\n"] {
            let files = [
                declares("k.ts", &before, &after, ""),
                fixed("s.ts", SUB),
                user("b.ts", IMPORT, added),
            ];
            assert_silent("static", &files);
        }
    }
}

#[test]
fn an_unclear_use_is_silent() {
    for modifier in MODIFIERS {
        for (head, added) in [
            ("import type { S } from './s';\n", USE),
            ("import * as a from './s';\n", "\nnew a.S().run();\n"),
            (IMPORT, "\nexport function g(S: any) {\n  return new S().run();\n}\n"),
            (
                IMPORT,
                "\nfunction g() {\n  class S {\n    run() {}\n  }\n  new S().run();\n}\n",
            ),
            (IMPORT, "\n// @ts-expect-error\nnew S().run();\n"),
            (IMPORT, "\nnew S()['run']();\n"),
            (IMPORT, "\n(new S() as any).run();\n"),
            (IMPORT, "\nexport const f = (s: S) => s.run();\n"),
        ] {
            assert_silent(added, &with_sub(modifier, SUB, head, added));
        }
    }
}
