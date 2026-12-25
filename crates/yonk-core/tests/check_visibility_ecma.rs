//! Beads yonk-wf7pb and yonk-1lp83.74 (static members): one side makes a member of a TypeScript class `private`
//! or `protected`, the other adds a use of it from outside. Git merges both
//! cleanly and the result does not compile. Every case checks git's own merged
//! text, with the narrowing side on either side.

use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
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

const PUBLIC: &str = "export class K {\n  run() {\n    return 1;\n  }\n}\n";
const IMPORT: &str = "import { K } from \"./k\";\n";
const USE: &str = "\nexport const f = (k: K) => k.run();\n";

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-visibility-ecma-{}-{}",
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

/// `k.ts` with `run` narrowed, and `b.ts` that imports `K` and gets `added`.
fn uses(modifier: &str, added: &str) -> [File; 2] {
    [home(modifier), user("b.ts", IMPORT, added)]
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

/// The bead's case, with `b.ts` new on one side.
#[test]
fn a_method_that_became_private_is_reported() {
    let using = "import { K } from \"./k\";\n\nexport const f = (k: K) => k.run();\n";
    let private = narrowed("private");
    for side in SIDES {
        let pick = |narrowing, using| match side {
            MergeSide::Ours => (narrowing, using),
            MergeSide::Theirs => (using, narrowing),
        };
        let (k_ours, k_theirs) = pick(private.as_str(), PUBLIC);
        let (b_ours, b_theirs) = pick("", using);
        let found = check_merge(&[
            FileVersions {
                path: "k.ts",
                base: PUBLIC,
                ours: k_ours,
                theirs: k_theirs,
                merged: &private,
            },
            FileVersions {
                path: "b.ts",
                base: "",
                ours: b_ours,
                theirs: b_theirs,
                merged: using,
            },
        ]);
        let (x, y) = names(side);
        let message = format!("{x} made `K.run` private, but {y} added a call of it in `b.ts`");
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].message, message);
        assert_eq!(found[0].kind, FindingKind::MissingField);
        assert_eq!(found[0].side, Some(side));
        assert_eq!(found[0].symbol, "K.run");
    }
}

#[test]
fn uses_from_outside_are_reported() {
    for modifier in ["private", "protected"] {
        for (added, what) in [
            (USE, "call"),
            ("\nexport function f(k: K) {\n  return k.run();\n}\n", "call"),
            ("\nexport const f = (k: K) => k?.run();\n", "call"),
            ("\nexport const f = (k?: K) => k!.run();\n", "call"),
            ("\nexport const f = (k: K<string>) => (k).run();\n", "call"),
            ("\nexport const f = (k: K) => k.run() + k.run();\n", "call"),
            ("\nexport const f = (k: K) => k.run;\n", "use"),
            ("\nexport const f = (k: K) => [1].map(k.run);\n", "use"),
            ("\nconst k: K = make();\nk.run();\n", "call"),
            ("\nexport let k: K;\nk.run();\n", "call"),
            ("\nfunction f() {\n  const k: K = make();\n  return () => k.run();\n}\n", "call"),
            // An outer `k` of another type does not matter.
            ("\nconst k = 1;\nfunction f(k: K) {\n  k.run();\n}\n", "call"),
        ] {
            assert_reported(&uses(modifier, added), "b.ts", "K.run", modifier, what);
        }
    }
    // Handing `k` on can't make a private member usable.
    let handed = "\nexport function f(k: K) {\n  log(k);\n  return k.run();\n}\n";
    assert_reported(&uses("private", handed), "b.ts", "K.run", "private", "call");
}

#[test]
fn every_way_to_import_the_class_by_name_is_followed() {
    for (head, class) in [
        ("import type { K } from './k';\n", "K"),
        ("import { type K } from './k';\n", "K"),
        ("import { K as L } from './k.js';\n", "L"),
        ("import other, { K } from './k';\n", "K"),
    ] {
        let added = USE.replace(": K", &format!(": {class}"));
        let files = [home("private"), user("b.ts", head, &added)];
        assert_reported(&files, "b.ts", "K.run", "private", "call");
    }
    let late = |modifier: &str| {
        let class = narrowed(modifier).replace("export ", "");
        format!("{class}export {{ K }};\n")
    };
    let before = late("").replace("   run", "  run");
    let files = [
        declares("src/k.ts", &before, &late("private"), ""),
        user("src/a/b.tsx", "import { K } from '../k';\n", USE),
    ];
    assert_reported(&files, "src/a/b.tsx", "K.run", "private", "call");
}

#[test]
fn every_kind_of_member_is_reported() {
    for (before, after) in [
        ("x = 1;", "private x = 1;"),
        ("public x = 1;", "protected x = 1;"),
        ("readonly x: number = 1;", "private readonly x: number = 1;"),
        ("get x() { return 1; }", "private get x() { return 1; }"),
        ("constructor(public x: number) {}", "constructor(private x: number) {}"),
        ("constructor(readonly x: number) {}", "constructor(protected readonly x: number) {}"),
        ("x(): void;\n  x(a?: number) {}", "private x(): void;\n  private x(a?: number) {}"),
    ] {
        let class = |member: &str| format!("export class K {{\n  {member}\n}}\n");
        let keyword = if after.contains("private") { "private" } else { "protected" };
        let files = [
            declares("k.ts", &class(before), &class(after), ""),
            user("b.ts", IMPORT, "\nexport const f = (k: K) => k.x;\n"),
        ];
        assert_reported(&files, "b.ts", "K.x", keyword, "use");
    }
}

/// A method that also became a getter: only one check reports the use.
#[test]
fn a_method_that_became_a_private_getter_is_reported_once() {
    let after = PUBLIC.replace("run()", "private get run()");
    let files = [
        declares("k.ts", PUBLIC, &after, ""),
        user("b.ts", IMPORT, USE),
    ];
    assert_reported(&files, "b.ts", "K.run", "private", "call");
}

#[test]
fn a_use_in_the_declaring_file_is_reported() {
    for head in [PUBLIC.to_string(), PUBLIC.replace("export ", "")] {
        let after = head.replace("run()", "private run()");
        let f = declares("k.ts", &head, &after, USE);
        for side in SIDES {
            // One file alone has no path.
            let (ours, theirs, merged) = f.sides(side);
            let found = check(Language::TypeScript, &f.base, ours, theirs, &merged);
            let (x, y) = names(side);
            assert_eq!(found.len(), 1, "{found:?}");
            assert_eq!(
                found[0].message,
                format!("{x} made `K.run` private, but {y} added a call of it")
            );
        }
        assert_reported(&[f], "k.ts", "K.run", "private", "call");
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
    let added = "\n  same(k: K) {\n    return k.run() + [k].map((k: K) => k.run()).length;\n  }\n";
    for modifier in ["private ", "protected "] {
        let file = File {
            path: "k.ts",
            base: class("", ""),
            narrowing: class(modifier, ""),
            using: class("", added),
        };
        assert_silent(modifier, &[file]);
    }
}

/// `k.ts` with a decorator function and the class, declared by `class`; the
/// using side has `using` for it.
fn decorated(modifier: &str, class: &str, using: &str) -> File {
    let text = |class: &str, member: &str| {
        format!("declare function dec(x: any): any;\n{class} {{\n  {member}() {{}}\n}}\n{PADS}")
    };
    File {
        path: "k.ts",
        base: text(class, "run"),
        narrowing: text(class, &format!("{modifier} run")),
        using: text(using, "run"),
    }
}

/// TypeScript counts a decorator of the class as inside it, also before
/// `export`, where it is outside the class's node.
#[test]
fn a_use_in_a_decorator_of_the_class_is_silent() {
    for modifier in ["private", "protected"] {
        for (class, using) in [
            ("export class K", "@dec((k: K) => k.run())\nexport class K"),
            (
                "export default class K",
                "@dec((k: K) => k.run())\nexport default class K",
            ),
            (
                "export abstract class K",
                "@dec((k: K) => k.run())\nexport abstract class K",
            ),
            ("class K", "@dec((k: K) => k.run())\nclass K"),
        ] {
            assert_silent(using, &[decorated(modifier, class, using)]);
        }
    }
    let added = "\ndeclare function dec(x: any): any;\n\
                 @dec((k: K) => k.run())\nexport class S extends K {}\n";
    assert_silent("a subclass", &uses("protected", added));
}

#[test]
fn a_use_in_a_plain_call_beside_the_class_is_reported() {
    for modifier in ["private", "protected"] {
        let mut file = decorated(modifier, "export class K", "export class K");
        file.using.push_str("\ndec((k: K) => k.run());\n");
        assert_reported(&[file], "k.ts", "K.run", modifier, "call");
    }
}

#[test]
fn a_protected_use_in_a_subclass_is_silent() {
    for body in ["return this.run();", "return super.run();", "return ((k: K) => k.run())(this);"] {
        let added = format!("\nexport class S extends K {{\n  go() {{\n    {body}\n  }}\n}}\n");
        assert_silent(body, &uses("protected", &added));
    }
}

#[test]
fn an_index_with_a_string_is_silent() {
    for modifier in ["private", "protected"] {
        assert_silent(modifier, &uses(modifier, "\nexport const f = (k: K) => k['run']();\n"));
    }
}

#[test]
fn a_receiver_without_a_plain_written_type_is_silent() {
    for added in [
        "\nexport const f = (k) => k.run();\n",
        "\nexport const f = k => k.run();\n",
        "\nconst k = new K();\nk.run();\n",
        "\nnew K().run();\n",
        "\nexport const f = (k: K | null) => k.run();\n",
        "\nexport const f = (k: K & Other) => k.run();\n",
        "\nexport const f = (k: Pick<K, 'run'>) => k.run();\n",
        "\nexport const f = (k: K[]) => k.run();\n",
        "\nexport const f = (k: any) => k.run();\n",
        "\nexport const f = (k: K) => (k as any).run();\n",
        "\nexport const f = (o: { k: K }) => o.k.run();\n",
        "\nexport const f = (...k: K) => o.run();\n",
        "\nk.run();\n",
    ] {
        assert_silent(added, &uses("private", added));
    }
}

#[test]
fn the_same_name_elsewhere_is_silent() {
    for added in [
        "\nclass J {\n  run() {}\n}\nexport const f = (j: J) => j.run();\n",
        "\nexport const f = (k: K, j: Other) => j.run(k);\n",
        "\nexport function run() {}\nrun();\n",
        "\nexport const o = { run: 1 };\n",
    ] {
        assert_silent(added, &uses("private", added));
    }
    // Another class of the file is narrowed.
    let two = |modifier: &str| format!("{PUBLIC}\nexport class J {{\n  {modifier}run() {{}}\n}}\n");
    let files = [
        declares("k.ts", &two(""), &two("private "), ""),
        user("b.ts", IMPORT, USE),
    ];
    assert_silent("another class", &files);
}

#[test]
fn a_receiver_that_may_be_something_else_is_silent() {
    for added in [
        "\nexport const f = (k: K) => list.map((k) => k.run());\n",
        "\nexport const f = (k: K) => list.map(k => k.run());\n",
        "\nexport const f = (k: K) => list.map(({ k }) => k.run());\n",
        "\nexport function f(k: K) {\n  for (const k of list) k.run();\n}\n",
        "\nexport function f(k: K) {\n  try {\n    one();\n  } catch (k) {\n    k.run();\n  }\n}\n",
        "\nexport function f(k: K) {\n  {\n    const k = one();\n    k.run();\n  }\n}\n",
        "\nexport function f(k: K) {\n  class k {}\n  k.run();\n}\n",
        "\nexport function f(k: K) {\n  k = one();\n  k.run();\n}\n",
        // `K` is another type.
        "\nexport function f<K extends Other>(k: K) {\n  return k.run();\n}\n",
        "\nfunction g() {\n  interface K { run(): void }\n  return (k: K) => k.run();\n}\n",
        // The error is expected.
        "\nexport function f(k: K) {\n  // @ts-expect-error\n  k.run();\n}\n",
        "\nexport function f(k: K) {\n  // @ts-ignore\n  k.run();\n}\n",
        "\ntype R = (k: K) => ReturnType<typeof k.run>;\n",
    ] {
        assert_silent(added, &uses("private", added));
    }
    // A subclass may make a protected member public.
    for added in [
        "\nexport const f = (k: K) => k instanceof S && k.run();\n",
        "\nexport const f = (k: K) => isS(k) && k.run();\n",
        "\nexport const f = (k: K) => k === s && k.run();\n",
        "\nexport const f = (k: K) => k.constructor === S && k.run();\n",
    ] {
        assert_silent(added, &uses("protected", added));
    }
    let guard = |m: &str| PUBLIC.replace("  run", &format!("  isS(): this is S {{ return true; }}\n  {m}run"));
    let files = [
        declares("k.ts", &guard(""), &guard("protected "), ""),
        user("b.ts", IMPORT, "\nexport const f = (k: K) => k.isS() && k.run();\n"),
    ];
    assert_silent("this is S", &files);
}

/// The guard is in the parent class, in a file the merge does not change, or
/// in one it does.
#[test]
fn a_receiver_an_inherited_guard_may_narrow_is_silent() {
    const PARENT: &str = "import type { S } from './k';\n\
                          export class P {\n  isS(): this is S {\n    return true;\n  }\n}\n";
    let class = |m: &str| {
        let k = narrowed(m).replace("class K", "class K extends P");
        format!("import {{ P }} from './p';\n{k}")
    };
    let before = class("").replace("   run", "  run");
    for added in [
        "\nexport const f = (k: K) => k.isS() && k.run();\n",
        "\nexport const f = (k: K) => k?.isS() && k.run();\n",
        "\nexport function f(k: K) {\n  if (!k!.isS()) return;\n  k.run();\n}\n",
        "\nexport const f = (k: K, a: 1) => (a ? 1 : k!.isS()) && k.run();\n",
    ] {
        let mut files = vec![
            declares("k.ts", &before, &class("protected"), ""),
            user("b.ts", IMPORT, added),
        ];
        assert_silent(added, &files);
        files.push(user("p.ts", PARENT, "\none();\n"));
        assert_silent(added, &files);
    }
    // A parent alone hides nothing, nor does reading another member.
    for added in [USE, "\nexport const f = (k: K) => k.size + k.run();\n"] {
        let files = [
            declares("k.ts", &before, &class("protected"), ""),
            user("b.ts", IMPORT, added),
        ];
        assert_reported(&files, "b.ts", "K.run", "protected", "call");
    }
}

/// TypeScript allows a protected use where `this` is the class, whether the
/// function declares that or gets it from where it is assigned.
#[test]
fn a_protected_use_where_this_may_be_the_class_is_silent() {
    for added in [
        "\nexport function f(this: K, k: K) { return k.run(); }\n",
        "\nexport function f(this: K) { const self: K = this; return [1].map(() => self.run()); }\n",
        "\nexport function* f(this: K, k: K) { yield k.run(); }\n",
        "\nexport const f = function (this: K, k: K) { return k.run(); };\n",
        "\nK.prototype.go = function (k: K) { return k.run(); };\n",
        "\nexport const o: ThisType<K> = { go(k: K) { return k.run(); } };\n",
    ] {
        assert_silent(added, &uses("protected", added));
    }
    // Private members are for the class's own body only.
    let added = "\nexport function f(this: K, k: K) { return k.run(); }\n";
    assert_reported(&uses("private", added), "b.ts", "K.run", "private", "call");
}

#[test]
fn a_class_that_may_be_another_is_silent() {
    for head in [
        "import { K } from 'k';\n",
        "import { K } from '@/k';\n",
        "import { K } from './other';\n",
        "import { K } from './barrel';\n",
        "import K from './k';\n",
        "import { J as K } from './k';\n",
        "declare const K: any;\n",
    ] {
        assert_silent(head, &[home("private"), user("b.ts", head, USE)]);
    }
    let mut two = Vec::from(uses("private", USE));
    two.push(user("k/index.ts", PUBLIC, "\none();\n"));
    assert_silent("two files fit", &two);

    let not_exported = |m: &str| narrowed(m).replace("export ", "");
    let before = PUBLIC.replace("export ", "");
    let files = [
        declares("k.ts", &before, &not_exported("private"), ""),
        user("b.ts", IMPORT, USE),
    ];
    assert_silent("not exported", &files);
}

#[test]
fn a_member_that_is_not_certain_is_silent() {
    let files = |before: &str, after: &str| {
        [declares("k.ts", before, after, ""), user("b.ts", IMPORT, USE)]
    };
    let private = narrowed("private");
    let statics = PUBLIC.replace("run()", "static run()");
    assert_silent("static", &files(&statics, &statics.replace("static", "private static")));
    let beside = |class: &str| format!("export interface K {{\n  a: 1;\n}}\n{class}");
    assert_silent("interface K", &files(&beside(PUBLIC), &beside(&private)));
    let pair = "export class K {\n  get run() { return 1; }\n  set run(v) {}\n}\n";
    assert_silent("a pair that disagrees", &files(pair, &pair.replace("set", "private set")));
    let computed = "export class K {\n  ['run']() {}\n}\n";
    assert_silent("computed", &files(computed, &computed.replace("['", "private ['")));
}

#[test]
fn a_break_the_merge_did_not_make_is_silent() {
    // Both changes on one side.
    let mut one_side = uses("private", "");
    one_side[1].narrowing = format!("{IMPORT}{PADS}{USE}");
    assert_silent("one side only", &one_side);

    // The narrowing side already has a use in another file.
    let mut files = Vec::from(uses("private", USE));
    let mut other = user("c.ts", IMPORT, "");
    other.narrowing.push_str(USE);
    files.push(other);
    assert_silent("already broken", &files);

    // The use is in base, and the other side only moves things around it.
    let head = format!("{IMPORT}{USE}");
    let edited = user("b.ts", &head, "\nexport const run = 1;\n");
    assert_silent("a use in base", &[home("private"), edited]);

    // The member was private before.
    let private = narrowed("private");
    let files = [
        declares("k.ts", &private, &private.replace("1;", "2;"), ""),
        user("b.ts", IMPORT, USE),
    ];
    assert_silent("private in base", &files);
    let files = [
        declares("k.ts", &narrowed("protected"), &private, ""),
        user("b.ts", IMPORT, USE),
    ];
    assert_silent("protected in base", &files);
}

const STATIC_USE: &str = "\nexport const u = K.run();\n";

fn static_class(modifier: &str) -> String {
    PUBLIC.replace("  run()", &format!("  {modifier}static run()"))
}

/// `k.ts` with `static run` narrowed by `modifier`.
fn static_home(modifier: &str) -> File {
    let after = static_class(&format!("{modifier} "));
    declares("k.ts", &static_class(""), &after, "")
}

/// [`static_home`], and `b.ts` that imports `K` and gets `added`.
fn static_uses(modifier: &str, added: &str) -> [File; 2] {
    [static_home(modifier), user("b.ts", IMPORT, added)]
}

/// The bead's case `ts-protected-static`, as it stands there.
#[test]
fn a_static_method_that_became_private_is_reported() {
    let base = "export class K {\n  static make() {\n    return 1;\n  }\n}\n";
    let private = base.replace("static", "private static");
    let (before, using) = (
        "export const u = 0;\n",
        "import { K } from './a';\nexport const u = K.make();\n",
    );
    for side in SIDES {
        let pick = |narrowing, using| match side {
            MergeSide::Ours => (narrowing, using),
            MergeSide::Theirs => (using, narrowing),
        };
        let (a_ours, a_theirs) = pick(private.as_str(), base);
        let (u_ours, u_theirs) = pick(before, using);
        let found = check_merge(&[
            FileVersions {
                path: "a.ts",
                base,
                ours: a_ours,
                theirs: a_theirs,
                merged: &git_merge(base, a_ours, a_theirs),
            },
            FileVersions {
                path: "u.ts",
                base: before,
                ours: u_ours,
                theirs: u_theirs,
                merged: &git_merge(before, u_ours, u_theirs),
            },
        ]);
        let (x, y) = names(side);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(
            found[0].message,
            format!("{x} made `K.make` private, but {y} added a call of it in `u.ts`")
        );
        assert_eq!(found[0].kind, FindingKind::MissingField);
        assert_eq!(found[0].side, Some(side));
        assert_eq!(found[0].symbol, "K.make");
    }
}

#[test]
fn static_uses_from_outside_are_reported() {
    for modifier in ["private", "protected"] {
        for (added, what) in [
            (STATIC_USE, "call"),
            ("\nexport const u = K?.run();\n", "call"),
            ("\nexport const u = (K).run();\n", "call"),
            ("\nexport const u = K.run;\n", "use"),
            ("\nexport function f() {\n  return K.run();\n}\n", "call"),
            ("\nexport const o = { go() { return K.run(); } };\n", "call"),
            // Unlike for an instance member, this `this` lets nothing in.
            ("\nexport const f = function (this: typeof K) { return K.run(); };\n", "call"),
            ("\nexport const k = new K();\nK.run();\n", "call"),
            ("\nexport const all = [K];\nexport const o = { K, k: K };\nK.run();\n", "call"),
            ("\nexport class S extends K {}\nK.run();\n", "call"),
            ("\nexport const f = (k: K, c = K) => K.run();\n", "call"),
        ] {
            assert_reported(&static_uses(modifier, added), "b.ts", "K.run", modifier, what);
        }
        let head = "import { K as L } from './k';\n";
        let files = [
            static_home(modifier),
            user("b.ts", head, "\nexport const u = L.run();\n"),
        ];
        assert_reported(&files, "b.ts", "K.run", modifier, "call");
    }
    // A subclass may use a protected member, and a function `K` is passed to
    // may be a guard, but neither makes a private one usable.
    for added in [
        "\nexport class A {\n  go() {\n    return K.run();\n  }\n}\n",
        "\nexport class S extends K {\n  go() {\n    return K.run();\n  }\n}\n",
        "\nlog(K);\nK.run();\n",
    ] {
        assert_reported(&static_uses("private", added), "b.ts", "K.run", "private", "call");
    }
}

#[test]
fn a_static_use_in_the_declaring_file_is_reported() {
    let late = |modifier: &str| {
        let class = static_class(modifier).replace("export ", "");
        format!("{class}export {{ K }};\n")
    };
    for modifier in ["private", "protected"] {
        let narrow = format!("{modifier} ");
        for (before, after) in [
            (static_class(""), static_class(&narrow)),
            (late(""), late(&narrow)),
        ] {
            let file = declares("k.ts", &before, &after, STATIC_USE);
            assert_reported(&[file], "k.ts", "K.run", modifier, "call");
        }
        let files = [
            declares("k.ts", &late(""), &late(&narrow), ""),
            user("b.ts", IMPORT, STATIC_USE),
        ];
        assert_reported(&files, "b.ts", "K.run", modifier, "call");
    }
}

#[test]
fn every_kind_of_static_member_is_reported() {
    for (before, after) in [
        ("static x = 1;", "private static x = 1;"),
        ("public static x = 1;", "protected static x = 1;"),
        ("static readonly x = 1;", "private static readonly x = 1;"),
        ("static get x() { return 1; }", "private static get x() { return 1; }"),
        ("static async x() {}", "protected static async x() {}"),
    ] {
        let class = |member: &str| format!("export class K {{\n  {member}\n}}\n");
        let keyword = if after.contains("private") { "private" } else { "protected" };
        let files = [
            declares("k.ts", &class(before), &class(after), ""),
            user("b.ts", IMPORT, "\nexport const u = K.x;\n"),
        ];
        assert_reported(&files, "b.ts", "K.x", keyword, "use");
    }
}

#[test]
fn a_static_use_inside_the_class_is_silent() {
    let class = |modifier: &str, added: &str| {
        format!(
            "export class K {{\n  {modifier}static run() {{\n    return 1;\n  }}\n\n  \
             pad() {{\n    one();\n    two();\n  }}\n{added}}}\n"
        )
    };
    for modifier in ["private ", "protected "] {
        for added in [
            "\n  static again() {\n    return K.run();\n  }\n",
            "\n  again() {\n    return [1].map(() => K.run());\n  }\n",
            "\n  static again = K.run();\n",
        ] {
            let file = File {
                path: "k.ts",
                base: class("", ""),
                narrowing: class(modifier, ""),
                using: class("", added),
            };
            assert_silent(added, &[file]);
        }
        let using = "@dec(() => K.run())\nexport class K";
        let mut file = decorated(modifier, "export class K", using);
        for text in [&mut file.base, &mut file.narrowing, &mut file.using] {
            *text = text.replace("run() {}", "static run() {}");
        }
        assert_silent(using, &[file]);
        for added in [
            "\nexport type R = ReturnType<typeof K.run>;\n",
            "\nexport const u = K['run']();\n",
        ] {
            assert_silent(added, &static_uses(modifier.trim(), added));
        }
    }
    let added = "\nexport class S extends K {\n  static go() {\n    return K.run();\n  }\n}\n";
    assert_silent(added, &static_uses("protected", added));
}

#[test]
fn a_static_use_on_a_name_bound_twice_is_silent() {
    for modifier in ["private", "protected"] {
        for added in [
            "\nexport const f = (K: any) => K.run();\n",
            "\nexport const f = K => K.run();\n",
            "\nexport function f() {\n  const K = one();\n  return K.run();\n}\n",
            "\nexport function f() {\n  function K() {}\n  return K.run();\n}\n",
            "\nexport function f() {\n  class K {}\n  return K.run();\n}\n",
            "\ntry {\n  one();\n} catch (K) {\n  K.run();\n}\n",
            "\nexport const f = ({ K }: any) => K.run();\n",
            "\nexport const f = ({ a: K }: any) => K.run();\n",
            "\nfor (const K of list) K.run();\n",
            "\nexport function f<K>(k: K) {\n  return K.run();\n}\n",
            // The other binding may be far from the use.
            "\nexport const f = (K: any) => 1;\nK.run();\n",
        ] {
            assert_silent(added, &static_uses(modifier, added));
        }
        let head = "import { K } from './k';\nimport { J as K } from './j';\n";
        assert_silent(head, &[static_home(modifier), user("b.ts", head, STATIC_USE)]);

        let beside = |m: &str| {
            format!("{}\nexport namespace K {{\n  export const a = 1;\n}}\n", static_class(m))
        };
        let files = [
            declares("k.ts", &beside(""), &beside(&format!("{modifier} ")), ""),
            user("b.ts", IMPORT, STATIC_USE),
        ];
        assert_silent("namespace K", &files);
    }
}

#[test]
fn a_static_use_through_an_import_in_doubt_is_silent() {
    for head in [
        "import { K } from 'k';\n",
        "import { K } from '@/k';\n",
        "import { K } from './other';\n",
        "import K from './k';\n",
        "import * as K from './k';\n",
        "import { J as K } from './k';\n",
        // Already an error before the merge.
        "import type { K } from './k';\n",
        "import { type K } from './k';\n",
    ] {
        assert_silent(head, &[static_home("private"), user("b.ts", head, STATIC_USE)]);
    }
    for export in ["export type { K };", "export { type K };"] {
        let class = |m: &str| format!("{}{export}\n", static_class(m).replace("export ", ""));
        let files = [
            declares("k.ts", &class(""), &class("private "), ""),
            user("b.ts", IMPORT, STATIC_USE),
        ];
        assert_silent(export, &files);
    }
    let mut two = Vec::from(static_uses("private", STATIC_USE));
    two.push(user("k/index.ts", &static_class(""), "\none();\n"));
    assert_silent("two files fit", &two);
}

/// A subclass may make a protected static member public.
#[test]
fn a_class_that_may_be_narrowed_to_a_subclass_is_silent() {
    for added in [
        "\nexport const u = isS(K) && K.run();\n",
        "\nexport const u = K === S && K.run();\n",
        "\nexport const u = K.isS() && K.run();\n",
    ] {
        assert_silent(added, &static_uses("protected", added));
    }
}

#[test]
fn a_static_and_an_instance_member_of_one_name_are_kept_apart() {
    let class = |statics: &str, instance: &str| {
        format!("export class K {{\n  {statics}static run() {{}}\n\n  {instance}run() {{}}\n}}\n")
    };
    for modifier in ["private", "protected"] {
        let narrow = format!("{modifier} ");
        let (statics, instance) = (class(&narrow, ""), class("", &narrow));
        let files = |after: &str, added: &str| {
            [
                declares("k.ts", &class("", ""), after, ""),
                user("b.ts", IMPORT, added),
            ]
        };
        assert_silent("the static one", &files(&statics, USE));
        assert_silent("the instance one", &files(&instance, STATIC_USE));
        assert_reported(&files(&statics, STATIC_USE), "b.ts", "K.run", modifier, "call");
        assert_reported(&files(&instance, USE), "b.ts", "K.run", modifier, "call");
    }
}

#[test]
fn a_static_break_the_merge_did_not_make_is_silent() {
    let mut one_side = static_uses("private", "");
    one_side[1].narrowing.push_str(STATIC_USE);
    assert_silent("one side only", &one_side);

    let mut files = Vec::from(static_uses("private", STATIC_USE));
    let mut other = user("c.ts", IMPORT, "");
    other.narrowing.push_str(STATIC_USE);
    files.push(other);
    assert_silent("already broken", &files);

    let head = format!("{IMPORT}{STATIC_USE}");
    let edited = user("b.ts", &head, "\nexport const run = 1;\n");
    assert_silent("a use in base", &[static_home("private"), edited]);

    let private = static_class("private ");
    for before in [&private, &static_class("protected ")] {
        let files = [
            declares("k.ts", before, &private.replace("1;", "2;"), ""),
            user("b.ts", IMPORT, STATIC_USE),
        ];
        assert_silent("narrowed in base", &files);
    }
}
