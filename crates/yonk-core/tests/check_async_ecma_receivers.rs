//! Bead yonk-1lp83.160: one side makes a TypeScript or JavaScript method
//! `async`, the other adds `this.run() + 1` in its class, or `k.run() + 1`
//! after `const k = new K()`. Git merges both cleanly and the result adds to a
//! promise. Every case checks git's own merged text, with the async side on
//! either side.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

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

const RUN: &str = "run(): number {\n    return 1;\n  }";
const ASYNC_RUN: &str = "async run(): Promise<number> {\n    return 1;\n  }";
const MID: &str = "mid() {\n    return 0;\n  }";
const HOME: &str = "export class K {\n  run(): number {\n    return 1;\n  }\n}\n";
const IMPORT: &str = "import { K } from './a';\n";
/// A new broken call on a `new K()`.
const NEW: &str = "\nexport function u() {\n  const k = new K();\n  return k.run() + 1;\n}\n";
/// A new method with a broken call on `this`.
const USE: &str = "use() {\n    return this.run() + 1;\n  }";

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-async-ecma-recv-{}-{}",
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

/// One file: base, the side that makes the function async, the calling side.
struct File {
    path: &'static str,
    base: String,
    making: String,
    calling: String,
}

/// The file with the function: `before` becomes `after` on one side, the other
/// appends `added`.
fn declares(path: &'static str, before: &str, after: &str, added: &str) -> File {
    File {
        path,
        base: format!("{before}{PADS}"),
        making: format!("{after}{PADS}"),
        calling: format!("{before}{PADS}{added}"),
    }
}

/// A file that starts with `head`, to which only the calling side adds `added`.
fn user(path: &'static str, head: &str, added: &str) -> File {
    declares(path, head, head, added)
}

impl File {
    /// ours, theirs and git's merge, with `side` the one that makes it async.
    fn sides(&self, side: MergeSide) -> (&str, &str, String) {
        let (ours, theirs) = match side {
            MergeSide::Ours => (&self.making, &self.calling),
            MergeSide::Theirs => (&self.calling, &self.making),
        };
        (ours, theirs, git_merge(&self.base, ours, theirs))
    }
}

fn check_files(files: &[File], side: MergeSide) -> Vec<Finding> {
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
    check_merge(&versions)
}

/// Exactly one finding, for `name` in the file at `path`, in both orders.
fn assert_broken(what: &str, files: &[File], path: &str, name: &str) {
    for side in SIDES {
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "{what} ({side:?}): {found:?}");
        let f = &found[0];
        assert_eq!(f.kind, FindingKind::ArityMismatch, "{what}");
        assert_eq!(f.symbol, name, "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        assert!(f.message.contains("without `await`"), "{}", f.message);
    }
}

/// No finding in either order, and not because a file can't be read.
fn assert_silent(what: &str, files: &[File]) {
    for f in files {
        let lang = Language::from_path(Path::new(f.path)).unwrap();
        for text in [&f.base, &f.making, &f.calling] {
            assert!(parse_entities(lang, text).is_ok(), "{what}:\n{text}");
        }
    }
    for side in SIDES {
        let found = check_files(files, side);
        assert!(found.is_empty(), "{what} ({side:?}): {found:?}");
    }
}

/// `text` with [`RUN`] made async.
fn made_async(text: &str) -> String {
    assert!(text.contains(RUN), "{text}");
    text.replacen(RUN, ASYNC_RUN, 1)
}

/// A class that starts with `head` and has [`RUN`], [`MID`] and `members`.
fn class(head: &str, members: &str) -> String {
    format!("{head} {{\n  {RUN}\n\n  {MID}\n\n  {members}\n}}\n")
}

/// `path` with class `head`: one side makes `run` async, the other adds
/// `members` to the class and `added` to the end of the file.
fn in_class(path: &'static str, head: &str, members: &str, added: &str) -> File {
    let base = class(head, "");
    File {
        path,
        making: format!("{}{PADS}", made_async(&base)),
        calling: format!("{}{PADS}{added}", class(head, members)),
        base: format!("{base}{PADS}"),
    }
}

/// Class `K` in `a.ts`, to which the calling side adds `members`.
fn on_this(members: &str) -> [File; 1] {
    [in_class("a.ts", "export class K", members, "")]
}

/// `K.run` made async in `a.ts`, and `added` to `u.ts`.
fn with_user(added: &str) -> [File; 2] {
    [
        declares("a.ts", HOME, &made_async(HOME), ""),
        user("u.ts", IMPORT, added),
    ]
}

/// A new function in `u.ts` that runs `body`.
fn body(body: &str) -> String {
    format!("\nexport async function u(x: any) {{\n  {body}\n}}\n")
}

fn assert_messages(files: &[File], path: &str) {
    assert_broken("smallest", files, path, "K.run");
    for (side, by, other) in [
        (MergeSide::Ours, "ours", "theirs"),
        (MergeSide::Theirs, "theirs", "ours"),
    ] {
        assert_eq!(
            check_files(files, side)[0].message,
            format!(
                "`K.run` was made async by {by}, but {other} added 1 call that uses its result \
                 without `await`"
            )
        );
    }
}

/// The bead's `ts-async-this`, word for word.
#[test]
fn an_operand_on_this_is_reported() {
    let base = "export class K {\n  run(): number {\n    return 1;\n  }\n\n  mid() {\n    \
                return 0;\n  }\n\n  use() {\n    return 0;\n  }\n}\n";
    let file = File {
        path: "a.ts",
        base: base.into(),
        making: made_async(base),
        calling: base.replace(
            "use() {\n    return 0;",
            "use() {\n    return this.run() + 1;",
        ),
    };
    assert_messages(&[file], "a.ts");
}

/// The bead's `ts-async-method-new`, word for word.
#[test]
fn an_operand_on_a_new_instance_is_reported() {
    let old = "export const u = 0;\n";
    let files = [
        File {
            path: "a.ts",
            base: HOME.into(),
            making: made_async(HOME),
            calling: HOME.into(),
        },
        File {
            path: "u.ts",
            base: old.into(),
            making: old.into(),
            calling: "import { K } from './a';\nexport function u() {\n  const k = new K();\n  \
                      return k.run() + 1;\n}\n"
                .into(),
        },
    ];
    assert_messages(&files, "u.ts");
}

#[test]
fn every_use_on_this_as_an_instance_is_reported() {
    for members in [
        USE,
        "use() {\n    if (this.run()) return 1;\n  }",
        "use() {\n    const r = this.run();\n    return r + 1;\n  }",
        "use() {\n    return (this)!.run() > 1;\n  }",
        "use(xs: number[]) {\n    return xs.map((x) => this.run() + x);\n  }",
        "get use() {\n    return this.run() + 1;\n  }",
        "constructor() {\n    one(this.run() + 1);\n  }",
        "use = this.run() + 1;",
        "use = () => this.run() + 1;",
    ] {
        assert_broken(members, &on_this(members), "a.ts", "K.run");
    }
    for head in [
        "class K",
        "export class K implements I",
        "export abstract class K",
    ] {
        assert_broken(head, &[in_class("a.ts", head, USE, "")], "a.ts", "K.run");
    }
    // A derived class without its own `run`.
    let sub = "\nclass L extends K {\n  other() {}\n}\n";
    let file = in_class("a.ts", "export class K", USE, sub);
    assert_broken(sub, &[file], "a.ts", "K.run");
}

#[test]
fn javascript_is_read_too() {
    let js = |text: &str| text.replace(": number", "").replace(": Promise<number>", "");
    let home = |members: &str| {
        let file = in_class("a.js", "export class K", members, "");
        File {
            path: file.path,
            base: js(&file.base),
            making: js(&file.making),
            calling: js(&file.calling),
        }
    };
    for members in [USE, "use = this.run() + 1;"] {
        assert_broken(members, &[home(members)], "a.js", "K.run");
    }
    assert_broken(
        "new",
        &[home(""), user("u.js", IMPORT, NEW)],
        "u.js",
        "K.run",
    );
    for members in [
        "static use = this.run() + 1;",
        "static use() {\n    return this.run() + 1;\n  }",
    ] {
        assert_silent(members, &[home(members)]);
    }
    let derived = in_class("a.js", "class B {}\nexport class K extends B", USE, "");
    let derived = File {
        path: "a.js",
        base: js(&derived.base),
        making: js(&derived.making),
        calling: js(&derived.calling),
    };
    assert_silent("extends", &[derived, user("u.js", IMPORT, NEW)]);
}

#[test]
fn every_receiver_of_the_class_is_reported() {
    for added in [
        NEW.to_string(),
        body("const k = new K();\n  if (k.run()) return 1;"),
        body("const k = new K();\n  const r = k.run();\n  return r + 1;"),
        body("const k = new K;\n  return () => k.run() + 1;"),
        "\nexport const k = new K();\nexport const n = k.run() + 1;\n".into(),
        body("const k: K = x;\n  return k.run() + 1;"),
        "\nexport function u(s: K) {\n  return s.run() + 1;\n}\n".into(),
    ] {
        assert_broken(&added, &with_user(&added), "u.ts", "K.run");
        let own = declares("a.ts", HOME, &made_async(HOME), &added);
        assert_broken(&added, &[own], "a.ts", "K.run");
    }
    let files = [
        declares("a.ts", HOME, &made_async(HOME), ""),
        user(
            "u.ts",
            "import { K as T } from './a';\n",
            &NEW.replace("new K", "new T"),
        ),
    ];
    assert_broken("alias", &files, "u.ts", "K.run");
}

#[test]
fn a_class_with_a_base_is_silent() {
    for head in [
        "class B {}\nexport class K extends B",
        "export class K extends B<string> implements I",
        "export class K extends mixin(B)",
    ] {
        assert_silent(head, &[in_class("a.ts", head, USE, NEW)]);
    }
    // The base class goes away on one side only.
    for (making, calling) in [("", " extends B"), (" extends B", "")] {
        // The members keep the two edits apart for git.
        let of = |base: &str, members: &str| {
            class(&format!("export class K{base}"), members)
                .replacen("{\n", "{\n  a = 1;\n\n  b = 2;\n\n", 1)
        };
        let file = File {
            path: "a.ts",
            base: format!("{}{PADS}", of(" extends B", "")),
            making: format!("{}{PADS}", made_async(&of(making, ""))),
            calling: format!("{}{PADS}{NEW}", of(calling, USE)),
        };
        assert_silent("a base in one version", &[file]);
    }
    // A written type is enough whatever the base.
    let typed = "\nexport function u(s: K) {\n  return s.run() + 1;\n}\n";
    let file = in_class("a.ts", "export class K extends B", "", typed);
    assert_broken("typed", &[file], "a.ts", "K.run");
}

#[test]
fn a_method_that_a_subclass_may_override_is_silent() {
    for sub in [
        "class L extends K {\n  run() {\n    return 2;\n  }\n}",
        "class L extends K {\n  run = () => 2;\n}",
        "class L extends K {\n  'run'() {\n    return 2;\n  }\n}",
        "class L extends K {\n  get run() {\n    return two;\n  }\n}",
        "class L extends K {\n  constructor(public run: () => number) {\n    super();\n  }\n}",
        "class L extends K {\n  constructor() {\n    super();\n    this.run = two;\n  }\n}",
        "class M extends K {}\nabstract class L extends M {\n  run() {\n    return 2;\n  }\n}",
        "const L = class extends K {\n  run() {\n    return 2;\n  }\n};",
        "const L = class L extends K {\n  run() {\n    return 2;\n  }\n};",
    ] {
        for (members, new) in [(USE, ""), ("", NEW)] {
            let added = format!("{new}\n{sub}\n");
            let same = in_class("a.ts", "export class K", members, &added);
            assert_silent(sub, &[same]);
            let home = in_class("a.ts", "export class K", members, new);
            let other = user("l.ts", IMPORT, &format!("\n{sub}\n"));
            assert_silent(sub, &[home, other]);
        }
    }
}

#[test]
fn another_this_is_silent() {
    for members in [
        "use() {\n    return function () {\n      return this.run() + 1;\n    };\n  }",
        "use() {\n    function f() {\n      return this.run() + 1;\n    }\n    return f;\n  }",
        "use() {\n    return { m() { return this.run() + 1; } };\n  }",
        "use() {\n    return { n: this.run() + 1 };\n  }",
        "use = { n: () => this.run() + 1 };",
        "static use() {\n    return this.run() + 1;\n  }",
        "static use = this.run() + 1;",
        "static {\n    one(this.run() + 1);\n  }",
        "use(this: Other) {\n    return this.run() + 1;\n  }",
        "use() {\n    return class {\n      m() {\n        return this.run() + 1;\n      }\n    };\n  }",
        "use() {\n    return (this as any).run() + 1;\n  }",
        "use() {\n    const self = this;\n    return self.run() + 1;\n  }",
        // The method is replaced.
        "use() {\n    this.run = other;\n    return this.run() + 1;\n  }",
        "use() {\n    (this as any).run = other;\n    return this.run() + 1;\n  }",
        // Uses that may want the promise.
        "async use() {\n    return (await this.run()) + 1;\n  }",
        "use() {\n    return this.run?.() + 1;\n  }",
        "use() {\n    return this.run();\n  }",
        "use() {\n    return this.other() + 1;\n  }",
    ] {
        assert_silent(members, &on_this(members));
    }
    let other = format!("\nclass J {{\n  {USE}\n}}\n");
    assert_silent(
        "another class",
        &[in_class("a.ts", "export class K", "", &other)],
    );
}

#[test]
fn a_variable_that_may_not_be_an_instance_is_silent() {
    for text in [
        "let k = new K();\n  return k.run() + 1;",
        "let k = new K();\n  k = x;\n  return k.run() + 1;",
        "var k = new K();\n  return k.run() + 1;",
        "var k = new K();\n  k = x;\n  return k.run() + 1;",
        "const k = new K() as any;\n  return k.run() + 1;",
        "const k: any = new K();\n  return k.run() + 1;",
        "const k = new L();\n  return k.run() + 1;",
        "const k = new x.K();\n  return k.run() + 1;",
        "const k = K();\n  return k.run() + 1;",
        "const { k } = new K();\n  return k.run() + 1;",
        "const k = new K();\n  return x.map((k) => k.run() + 1);",
        "const k = new K();\n  {\n    const k = x;\n    return k.run() + 1;\n  }",
        "const k = new K();\n  k.run = x;\n  return k.run() + 1;",
        "class K {}\n  const k = new K();\n  return k.run() + 1;",
        "const k = new K();\n  return (await k.run()) + 1;",
        "return new K().run() + 1;",
    ] {
        assert_silent(text, &with_user(&body(text)));
    }
    let parameter = NEW.replace("u()", "u(K: any)");
    assert_silent("parameter", &with_user(&parameter));
    for import in ["import { K } from './b';\n", "import { K } from 'a';\n"] {
        let home = declares("a.ts", HOME, &made_async(HOME), "");
        assert_silent(import, &[home, user("u.ts", import, NEW)]);
    }
}

#[test]
fn a_method_that_may_have_returned_a_promise_is_silent() {
    for (before, after) in [
        (
            "run(): Promise<number> {\n    return one();\n  }",
            "async run(): Promise<number> {\n    return one();\n  }",
        ),
        (
            "run(): any {\n    return one();\n  }",
            "async run(): Promise<any> {\n    return one();\n  }",
        ),
        (
            "run() {\n    return fetch(u);\n  }",
            "async run() {\n    return fetch(u);\n  }",
        ),
    ] {
        let mut file = in_class("a.ts", "export class K", USE, NEW);
        file.base = file.base.replace(RUN, before);
        file.calling = file.calling.replace(RUN, before);
        file.making = file.making.replace(ASYNC_RUN, after);
        assert!(file.making.contains(after));
        assert_silent(before, &[file]);
    }
}

#[test]
fn a_break_the_merge_did_not_cause_is_silent() {
    let plain = class("export class K", "");
    let used = class("export class K", USE);
    let file = |base: String, making: String, calling: String| File {
        path: "a.ts",
        base: format!("{base}{PADS}"),
        making: format!("{making}{PADS}"),
        calling: format!("{calling}{PADS}"),
    };
    let new = |text: &str| format!("{text}{NEW}");
    let edit = |text: &str| format!("{text}\n// An edit.\n");
    for (before, bad) in [(plain.clone(), used), (plain.clone(), new(&plain))] {
        let mut old = file(bad.clone(), made_async(&bad), bad.clone());
        old.calling = edit(&old.calling);
        assert_silent("in base", &[old]);
        let both = file(before.clone(), made_async(&bad), bad.clone());
        assert_silent("on both sides", &[both]);
        let mut alone = file(before.clone(), made_async(&bad), before.clone());
        assert_silent("one side only", &[alone]);
        alone = file(before.clone(), made_async(&bad), before.clone());
        alone.calling = edit(&alone.calling);
        assert_silent("the async side's own call", &[alone]);
        let before = made_async(&before);
        let mut already = file(before.clone(), before, made_async(&bad));
        already.making = edit(&already.making);
        assert_silent("async in base", &[already]);
    }
    let old = NEW.replace("const k", "let k");
    let respelled = File {
        path: "u.ts",
        base: format!("{IMPORT}{old}{PADS}"),
        making: format!("{IMPORT}{old}{PADS}"),
        calling: format!("{IMPORT}{NEW}{PADS}"),
    };
    let home = declares("a.ts", HOME, &made_async(HOME), "");
    assert_silent("`let` to `const`", &[home, respelled]);
}

#[test]
fn calls_in_one_file_are_counted_in_one_finding() {
    let members = "use() {\n    return this.run() + 1 + this.run();\n  }";
    let file = in_class("a.ts", "export class K", members, NEW);
    let found = check_files(&[file], MergeSide::Ours);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].message.contains("3 calls that use their result"),
        "{found:?}"
    );
}
