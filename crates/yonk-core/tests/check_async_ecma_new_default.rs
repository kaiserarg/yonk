//! Bead yonk-1lp83.295: one side makes a TypeScript or JavaScript method or
//! default export `async`, the other adds `new K().load() + 1`, or `load() + 1`
//! after `import load from './a'`. Git merges both cleanly and the result adds
//! to a promise. Every case checks git's own merged text, with the async side
//! on either side.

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

const HOME: &str = "export class K {\n  load(): number {\n    return 1;\n  }\n}\n";
const ASYNC_HOME: &str =
    "export class K {\n  async load(): Promise<number> {\n    return 1;\n  }\n}\n";
const DEFAULT: &str = "export default function load(): number {\n  return 1;\n}\n";
const ASYNC_DEFAULT: &str =
    "export default async function load(): Promise<number> {\n  return 1;\n}\n";
const IMPORT: &str = "import { K } from './a';\n";
const IMPORT_DEFAULT: &str = "import load from './a';\n";


/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-async-ecma-new-default-{}-{}",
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

/// A new function that runs `body`.
fn body(body: &str) -> String {
    format!("\nexport async function u(x: any) {{\n  {body}\n}}\n")
}

/// `K.load` made async in `a.ts`, and `added` to `u.ts`, which starts with
/// `import`.
fn class_user(import: &str, added: &str) -> [File; 2] {
    [
        declares("a.ts", HOME, ASYNC_HOME, ""),
        user("u.ts", import, added),
    ]
}

/// The same for the default export `load`.
fn default_user(import: &str, added: &str) -> [File; 2] {
    [
        declares("a.ts", DEFAULT, ASYNC_DEFAULT, ""),
        user("u.ts", import, added),
    ]
}

/// `a.ts` goes from `before` to `after`, and `u.ts` adds a call of the default
/// import.
fn default_form(before: &str, after: &str) -> [File; 2] {
    [
        declares("a.ts", before, after, ""),
        user("u.ts", IMPORT_DEFAULT, &body("return load() + 1;")),
    ]
}

/// The finding for `name` in `b.ts`, with its whole message.
fn assert_messages(files: &[File], name: &str) {
    assert_broken("smallest", files, "b.ts", name);
    for (side, by, other) in [
        (MergeSide::Ours, "ours", "theirs"),
        (MergeSide::Theirs, "theirs", "ours"),
    ] {
        assert_eq!(
            check_files(files, side)[0].message,
            format!(
                "`{name}` was made async by {by}, but {other} added 1 call that uses its result \
                 without `await`"
            )
        );
    }
}

/// The bead's files: `a.ts` goes from `before` to `after`, `b.ts` to `calling`.
fn bead(before: &str, after: &str, calling: &str) -> [File; 2] {
    let old = "export function z(): number {\n  return 0;\n}\n";
    [
        File {
            path: "a.ts",
            base: before.into(),
            making: after.into(),
            calling: before.into(),
        },
        File {
            path: "b.ts",
            base: old.into(),
            making: old.into(),
            calling: calling.into(),
        },
    ]
}

/// The bead's `ts-async-let`, word for word.
#[test]
fn an_operand_on_new_itself_is_reported() {
    let calling = "import { K } from \"./a\";\n\nexport function z(): number {\n  return 0;\n}\n\n\
                   export function f() {\n  return new K().load() + 1;\n}\n";
    assert_messages(&bead(HOME, ASYNC_HOME, calling), "K.load");
}

/// The bead's `ts-async-default`, word for word.
#[test]
fn an_operand_of_a_default_import_is_reported() {
    let calling = "import load from \"./a\";\n\nexport function z(): number {\n  return 0;\n}\n\n\
                   export function f() {\n  return load() + 1;\n}\n";
    assert_messages(&bead(DEFAULT, ASYNC_DEFAULT, calling), "load");
}

#[test]
fn every_use_of_a_new_instance_is_reported() {
    for text in [
        "return (new K()).load() + 1;",
        "return new K(x).load() > 1;",
        "const h = new K().load();\n  return h + 1;",
        "if (new K().load()) return 1;",
        "return !new K().load();",
    ] {
        let added = body(text);
        assert_broken(text, &class_user(IMPORT, &added), "u.ts", "K.load");
        let own = declares("a.ts", HOME, ASYNC_HOME, &added);
        assert_broken(text, &[own], "a.ts", "K.load");
    }
    let alias = class_user(
        "import { K as C } from './a';\n",
        &body("return new C().load() + 1;"),
    );
    assert_broken("alias", &alias, "u.ts", "K.load");
    // A derived class that keeps the method.
    let sub = body("class L extends K {}\n  return new K().load() + 1;");
    assert_broken("subclass", &class_user(IMPORT, &sub), "u.ts", "K.load");
}

#[test]
fn every_use_of_a_default_import_is_reported() {
    for text in [
        "return load() + 1;",
        "return load() === 1;",
        "const h = load();\n  return h + 1;",
        "if (load()) return 1;",
    ] {
        let files = default_user(IMPORT_DEFAULT, &body(text));
        assert_broken(text, &files, "u.ts", "load");
    }
    for import in [
        "import go from './a';\n",
        "import { default as go } from './a';\n",
        "import go, { x as y } from './a';\n",
        "import go, * as a from './a';\n",
    ] {
        let files = default_user(import, &body("return go() + 1;"));
        assert_broken(import, &files, "u.ts", "load");
    }
    // Exported in both ways.
    let both = |text: &str| format!("{text}export {{ load }};\n");
    for (import, call) in [
        (IMPORT_DEFAULT, "load()"),
        ("import { load } from './a';\n", "load()"),
        ("import * as a from './a';\n", "a.load()"),
    ] {
        let files = [
            declares("a.ts", &both(DEFAULT), &both(ASYNC_DEFAULT), ""),
            user("u.ts", import, &body(&format!("return {call} + 1;"))),
        ];
        assert_broken(import, &files, "u.ts", "load");
    }
}

#[test]
fn javascript_is_read_too() {
    let js = |text: &str| text.replace(": number", "").replace(": Promise<number>", "");
    let added = |call: &str| format!("\nexport function u() {{\n  return {call} + 1;\n}}\n");
    let files = [
        declares("a.js", &js(HOME), &js(ASYNC_HOME), ""),
        user("u.js", IMPORT, &added("new K().load()")),
    ];
    assert_broken("new", &files, "u.js", "K.load");
    let files = [
        declares("a.js", &js(DEFAULT), &js(ASYNC_DEFAULT), ""),
        user("u.js", IMPORT_DEFAULT, &added("load()")),
    ];
    assert_broken("default", &files, "u.js", "load");
}

#[test]
fn a_use_that_may_want_the_promise_is_silent() {
    for text in [
        "return (await CALL) + 1;",
        "const h = await CALL;\n  return h + 1;",
        "return CALL;",
        "return Promise.all([CALL]);",
        "const h = CALL;\n  return Promise.all([h]);",
        "return CALL.then((n) => n + 1);",
        "one(CALL);",
    ] {
        let of = |call: &str| body(&text.replace("CALL", call));
        assert_silent(text, &class_user(IMPORT, &of("new K().load()")));
        assert_silent(text, &default_user(IMPORT_DEFAULT, &of("load()")));
    }
    let optional = body("return new K().load?.() + 1;");
    assert_silent("optional", &class_user(IMPORT, &optional));
    let optional = body("return load?.() + 1;");
    assert_silent("optional", &default_user(IMPORT_DEFAULT, &optional));
}

#[test]
fn a_class_that_may_not_be_the_receivers_is_silent() {
    let new = body("return new K().load() + 1;");
    let based = |text: &str| text.replace("class K", "class K extends B");
    let files = [
        declares("a.ts", &based(HOME), &based(ASYNC_HOME), ""),
        user("u.ts", IMPORT, &new),
    ];
    assert_silent("a base", &files);
    let sub = "\nclass L extends K {\n  load() {\n    return 2;\n  }\n}\n";
    assert_silent("override", &class_user(IMPORT, &format!("{new}{sub}")));
    let [home, used] = class_user(IMPORT, &new);
    let other = user("l.ts", IMPORT, sub);
    assert_silent("override in another file", &[home, used, other]);
    for text in [
        "class K {}\n  return new K().load() + 1;",
        "return x.map((K) => new K().load() + 1);",
        "return new x.K().load() + 1;",
        "return new L().load() + 1;",
        "return (new K() as any).load() + 1;",
        "return new K().other() + 1;",
        "K.prototype.load = x;\n  return new K().load() + 1;",
    ] {
        assert_silent(text, &class_user(IMPORT, &body(text)));
        let own = declares("a.ts", HOME, ASYNC_HOME, &body(text));
        assert_silent(text, &[own]);
    }
    for import in [
        "import { K } from './b';\n",
        "import { K } from 'a';\n",
        "import K from './a';\n",
        "import { K } from './a';\nvi.mock('./a');\n",
    ] {
        assert_silent(import, &class_user(import, &new));
    }
    let default = |text: &str| text.replace("export class", "export default class");
    let files = [
        declares("a.ts", &default(HOME), &default(ASYNC_HOME), ""),
        user("u.ts", "import K from './a';\n", &new),
    ];
    assert_silent("a default class", &files);
    let files = [
        declares(
            "a.ts",
            "export class K {\n  load() {\n    return one();\n  }\n}\n",
            "export class K {\n  async load() {\n    return one();\n  }\n}\n",
            "",
        ),
        user("u.ts", IMPORT, &new),
    ];
    assert_silent("perhaps a promise before", &files);
}

#[test]
fn a_default_export_that_is_not_one_plain_function_is_silent() {
    let sync = DEFAULT.replace("export default ", "");
    let made = ASYNC_DEFAULT.replace("export default ", "");
    for export in [
        "export default load;\n",
        "export { load as default };\n",
        "export default wrap(load);\n",
        "export default { load };\n",
        "export { load };\n",
    ] {
        let files = default_form(&format!("{sync}{export}"), &format!("{made}{export}"));
        assert_silent(export, &files);
    }
    for (before, after) in [
        (
            "export default function (): number {\n  return 1;\n}\n",
            "export default async function (): Promise<number> {\n  return 1;\n}\n",
        ),
        (
            "export default (): number => 1;\n",
            "export default async (): Promise<number> => 1;\n",
        ),
        (
            "export default function* load() {\n  yield 1;\n}\n",
            "export default async function* load() {\n  yield 1;\n}\n",
        ),
        (
            "export default function load(): Promise<number> {\n  return one();\n}\n",
            "export default async function load(): Promise<number> {\n  return one();\n}\n",
        ),
        (
            "export function load(): number {\n  return 1;\n}\nexport default 1;\n",
            "export async function load(): Promise<number> {\n  return 1;\n}\nexport default 1;\n",
        ),
        // Only one side makes it the default.
        (
            "export function load(): number {\n  return 1;\n}\n",
            ASYNC_DEFAULT,
        ),
    ] {
        assert_silent(before, &default_form(before, after));
    }
    let overload = "export default function load(a: string): number;\n";
    let files = default_form(
        &format!("{overload}{DEFAULT}"),
        &format!("{overload}{ASYNC_DEFAULT}"),
    );
    assert_silent("overloads", &files);
}

#[test]
fn another_meaning_of_the_import_is_silent() {
    let call = body("return load() + 1;");
    for import in [
        "import { load } from './a';\n",
        "import type load from './a';\n",
        "import load from './b';\n",
        "import load from 'a';\n",
        "import load from './a';\nvi.mock('./a');\n",
        "import load = require('./a');\n",
    ] {
        assert_silent(import, &default_user(import, &call));
    }
    for call in ["a.load()", "a.default()"] {
        let added = body(&format!("return {call} + 1;"));
        let files = default_user("import * as a from './a';\n", &added);
        assert_silent(call, &files);
    }
    for text in [
        "const load = x;\n  return load() + 1;",
        "return x.map((load) => load() + 1);",
        "return x.load() + 1;",
    ] {
        assert_silent(text, &default_user(IMPORT_DEFAULT, &body(text)));
    }
    let [home, used] = default_user(IMPORT_DEFAULT, &call);
    let twin = user("a/index.ts", "export default 1;\n", "\none();\n");
    assert_silent("two files fit", &[home, used, twin]);
}

/// Both features: the declaring file before and after, and a file with a broken
/// call.
fn broken_users() -> [(&'static str, &'static str, String, String); 2] {
    let user = |import: &str, call: &str| {
        let added = body(&format!("return {call} + 1;"));
        (format!("{import}{PADS}"), format!("{import}{PADS}{added}"))
    };
    let (new, used) = user(IMPORT, "new K().load()");
    let (default, called) = user(IMPORT_DEFAULT, "load()");
    [
        (HOME, ASYNC_HOME, new, used),
        (DEFAULT, ASYNC_DEFAULT, default, called),
    ]
}

#[test]
fn a_break_the_merge_did_not_cause_is_silent() {
    let edit = |text: &str| format!("// An edit.\n{text}");
    for (sync, made, plain, used) in broken_users() {
        let home = || declares("a.ts", sync, made, "");
        let file = |base: &str, making: &str, calling: &str| File {
            path: "u.ts",
            base: base.into(),
            making: making.into(),
            calling: calling.into(),
        };
        assert_broken(
            "the control",
            &[home(), file(&plain, &plain, &used)],
            "u.ts",
            if sync == HOME { "K.load" } else { "load" },
        );
        assert_silent("in base", &[home(), file(&used, &used, &edit(&used))]);
        assert_silent("on both sides", &[home(), file(&plain, &used, &used)]);
        let own = file(&plain, &used, &edit(&plain));
        assert_silent("the async side's own call", &[home(), own]);
        let already = declares("a.ts", made, made, "");
        assert_silent("async in base", &[already, file(&plain, &plain, &used)]);
        let never = declares("a.ts", sync, sync, "");
        assert_silent("never async", &[never, file(&plain, &plain, &used)]);
    }
}

#[test]
fn an_old_call_in_another_spelling_is_silent() {
    let of = |import: &str, text: &str| format!("{import}{PADS}{}", body(text));
    let file = |old: String, new: String| File {
        path: "u.ts",
        base: old.clone(),
        making: old,
        calling: new,
    };
    let home = declares("a.ts", HOME, ASYNC_HOME, "");
    let old = of(IMPORT, "let k = new K();\n  return k.load() + 1;");
    let new = of(IMPORT, "return new K().load() + 1;");
    assert_silent("a variable", &[home, file(old, new)]);
    for (import, call) in [
        ("import load from './barrel';\n", "load()"),
        ("import { load } from './barrel';\n", "load()"),
        ("import { go } from './barrel';\n", "go()"),
        ("import { default as go } from './a';\n", "go()"),
        ("import * as a from './a';\n", "a.default()"),
    ] {
        let home = declares("a.ts", DEFAULT, ASYNC_DEFAULT, "");
        let old = of(import, &format!("return {call} + 1;"));
        let new = of(IMPORT_DEFAULT, "return load() + 1;");
        assert_silent(import, &[home, file(old, new)]);
    }
    // The same when the function has a named export too.
    let both = |text: &str| format!("{text}export {{ load }};\n");
    for (import, call) in [
        ("import go from './a';\n", "go()"),
        ("import * as a from './a';\n", "a.default()"),
    ] {
        let home = declares("a.ts", &both(DEFAULT), &both(ASYNC_DEFAULT), "");
        let old = of(import, &format!("return {call} + 1;"));
        let new = of("import * as a from './a';\n", "return a.load() + 1;");
        assert_silent(import, &[home, file(old, new)]);
    }
}
