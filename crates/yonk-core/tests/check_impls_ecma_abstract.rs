//! A TypeScript class that extends an abstract class and lacks the abstract
//! member the other side adds to it (bead yonk-1lp83.189). Git merges these
//! clean.
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

/// Git's line merge of the three texts, which must be clean.
fn git_merge(name: &str, base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "yonk-impls-ecma-abstract-{}-{id}",
        std::process::id()
    ));
    std::fs::create_dir(&dir).unwrap();
    for (file, text) in [("base", base), ("ours", ours), ("theirs", theirs)] {
        std::fs::write(dir.join(file), text).unwrap();
    }
    let output = Command::new("git")
        .current_dir(&dir)
        .args(["merge-file", "-p", "ours", "base", "theirs"])
        .output()
        .unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    assert!(output.status.success(), "{name}: git conflicts: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// A file of a merge: its path, its base text, and what the side that adds
/// the abstract method (`a`) and the other side (`b`) make of it.
struct File {
    path: &'static str,
    base: String,
    a: String,
    b: String,
}

/// A file that only the side adding the abstract method changes.
fn by_a(path: &'static str, base: &str, a: &str) -> File {
    let [base, a] = [base, a].map(str::to_string);
    let b = base.clone();
    File { path, base, a, b }
}

/// A file that only the other side changes.
fn by_b(path: &'static str, base: &str, b: &str) -> File {
    let [base, b] = [base, b].map(str::to_string);
    let a = base.clone();
    File { path, base, a, b }
}

/// The findings of [`check_merge`] on git's merge of the files, with the side
/// that made the `a` changes, in both side orders. Every text has to parse.
fn merge_all(name: &str, files: &[File]) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|side| {
        let texts: Vec<_> = files
            .iter()
            .map(|f| {
                let (ours, theirs) = match side {
                    MergeSide::Ours => (&f.a, &f.b),
                    MergeSide::Theirs => (&f.b, &f.a),
                };
                let merged = git_merge(name, &f.base, ours, theirs);
                for src in [&f.base, ours, theirs, &merged] {
                    let lang = match f.path.ends_with(".tsx") {
                        true => Language::Tsx,
                        false => Language::TypeScript,
                    };
                    let parsed = parse_entities(lang, src);
                    assert!(parsed.is_ok(), "{name}: {parsed:?}\n{src}");
                }
                (ours, theirs, merged)
            })
            .collect();
        let versions: Vec<_> = files
            .iter()
            .zip(&texts)
            .map(|(f, (ours, theirs, merged))| FileVersions {
                path: f.path,
                base: &f.base,
                ours,
                theirs,
                merged,
            })
            .collect();
        (side, check_merge(&versions))
    })
}

/// One finding, about `class` in the file `path` and the abstract class
/// `base`, whose message names `what` ("member `run`") and `home`.
fn assert_finds(
    name: &str,
    [class, path]: [&str; 2],
    what: &str,
    base: &str,
    home: &str,
    files: &[File],
) {
    for (side, found) in merge_all(name, files) {
        let [f] = found.as_slice() else {
            panic!("{name}, {side:?}: {found:?}");
        };
        // `yonk check` exits 2 for every kind but `BothEdited`.
        assert_eq!(f.kind, FindingKind::MissingField, "{name}");
        assert_eq!(f.path.as_deref(), Some(path), "{name}");
        assert_eq!((f.symbol.as_str(), f.side), (base, Some(side)), "{name}");
        let by = match side {
            MergeSide::Ours => "ours",
            MergeSide::Theirs => "theirs",
        };
        let it = if what.starts_with("members") {
            "them"
        } else {
            "it"
        };
        let want = format!(
            "{by} added abstract {what} to `{base}`{home}, but class `{class}`, which extends \
             it, lacks {it} in the merge"
        );
        assert_eq!(f.message, want, "{name}");
    }
}

/// [`assert_finds`] for `S` in `b.ts` that lacks `run` of `K` in `a.ts`.
fn assert_finds_s(name: &str, files: &[File]) {
    assert_finds(name, ["S", "b.ts"], "member `run`", "K", " (a.ts)", files);
}

fn assert_silent(name: &str, files: &[File]) {
    for (side, found) in merge_all(name, files) {
        assert_eq!(found, [], "{name}, {side:?}");
    }
}

const K: &str = "export abstract class K {\n  z() {}\n}\n";
const RUN: &str = "  abstract run(): void;\n";
const USER: &str = "import { K } from \"./a\";\nexport type Z = K;\n";
const S: &str = "export class S extends K {}\n";

/// `text` with `member` as the first member of each class whose body starts
/// after `open`.
fn with(text: &str, open: &str, member: &str) -> String {
    assert!(text.contains(open), "{open} in {text}");
    text.replacen(open, &format!("{open}{member}"), 1)
}

/// The file of `K`, to which one side adds `member`.
fn k_file(member: &str) -> File {
    by_a("a.ts", K, &with(K, "K {\n", member))
}

/// `b.ts`, to which the other side adds `new`.
fn user(new: &str) -> File {
    by_b("b.ts", USER, &format!("{USER}{new}"))
}

/// A file with `text` in every version, to which the `a` side adds a line.
fn also(path: &'static str, text: &str) -> File {
    by_a(path, text, &format!("{text}\nexport const zzz = 1;\n"))
}

#[test]
fn ts_abstract_member() {
    let files = [
        by_a(
            "a.ts",
            "export abstract class K { z() {} }\n",
            "export abstract class K { z() {}\n  abstract run(): void }\n",
        ),
        by_b(
            "b.ts",
            "import { K } from \"./a\"\nexport type Z = K\n",
            "import { K } from \"./a\"\nexport type Z = K\nexport class S extends K {}\n",
        ),
    ];
    assert_finds_s("ts-abstract-member", &files);
}

#[test]
fn reports_every_kind_of_abstract_member() {
    for member in [
        "  abstract run: string;\n",
        "  abstract readonly run: string;\n",
        "  abstract get run(): string;\n",
        "  abstract set run(x: string);\n",
        "  protected abstract run(): void;\n",
        "  public abstract run(): void;\n",
        "  abstract \"run\"(): void;\n",
    ] {
        assert_finds_s(member, &[k_file(member), user(S)]);
    }
    let two = "  abstract run(): void;\n  abstract size: number;\n";
    let what = "members `run`, `size`";
    let files = [k_file(two), user(S)];
    assert_finds("two members", ["S", "b.ts"], what, "K", " (a.ts)", &files);
}

#[test]
fn reports_every_way_to_name_the_class() {
    let generic = K.replace("class K", "class K<T>");
    let files = [
        by_a("a.ts", &generic, &with(&generic, "{\n", RUN)),
        by_b("b.ts", "import { K } from \"./a\";\nexport type Z = K<string>;\n", "import { K } from \"./a\";\nexport type Z = K<string>;\nexport class S extends K<string> {}\n"),
    ];
    assert_finds_s("K<string>", &files);

    let default = K.replace("export", "export default");
    let head = USER.replace("{ K }", "K");
    let files = [
        by_a("a.ts", &default, &with(&default, "{\n", RUN)),
        by_b("b.ts", &head, &format!("{head}{S}")),
    ];
    assert_finds_s("a default export", &files);

    let head = "import { K as L } from \"./a\";\nexport type Z = L;\n";
    let new = format!("{head}{}", S.replace("K", "L"));
    let files = [k_file(RUN), by_b("b.ts", head, &new)];
    assert_finds_s("an alias", &files);

    let one = format!("{K}\nexport const x = 1;\n\nexport const y = 2;\n");
    let files = [File {
        path: "a.ts",
        a: with(&one, "K {\n", RUN),
        b: format!("{one}\n{S}"),
        base: one,
    }];
    assert_finds("one file", ["S", "a.ts"], "member `run`", "K", "", &files);

    let files = [k_file(RUN), by_b("b.tsx", USER, &format!("{USER}{S}"))];
    assert_finds(
        "tsx",
        ["S", "b.tsx"],
        "member `run`",
        "K",
        " (a.ts)",
        &files,
    );
}

#[test]
fn reports_through_other_classes() {
    let new = "abstract class B extends K {}\nexport class S extends B {}\n";
    assert_finds_s("a new abstract class between", &[k_file(RUN), user(new)]);

    let new = "class B extends K {}\nexport class S extends B {}\n";
    let files = [k_file(RUN), user(new)];
    let b = ["B", "b.ts"];
    assert_finds(
        "a new class between",
        b,
        "member `run`",
        "K",
        " (a.ts)",
        &files,
    );

    // Only `B` is known to every version.
    let old = "export abstract class B {\n  z() {}\n}\n";
    let a = "import { K } from \"./k\";\nexport abstract class B extends K {\n  z() {}\n}\n";
    let k = format!("export abstract class K {{\n{RUN}}}\n");
    let head = USER.replace("K", "B");
    let files = [
        by_a("k.ts", "", &k),
        by_a("a.ts", old, a),
        by_b("b.ts", &head, &format!("{head}{}", S.replace("K", "B"))),
    ];
    assert_finds(
        "a new base",
        ["S", "b.ts"],
        "member `run`",
        "B",
        " (a.ts)",
        &files,
    );
}

#[test]
fn reports_other_ways_to_break_it() {
    let old = with(K, "K {\n", "  run(): void {}\n");
    let files = [by_a("a.ts", &old, &with(K, "K {\n", RUN)), user(S)];
    assert_finds_s("a concrete member made abstract", &files);

    let old = format!("{USER}export abstract class S extends K {{}}\n");
    let files = [k_file(RUN), by_b("b.ts", &old, &format!("{USER}{S}"))];
    assert_finds_s("S no longer abstract", &files);

    let old = format!("export abstract class L {{\n{RUN}}}\n\n{K}");
    let files = [by_a("a.ts", &old, &with(&old, "K {\n", RUN)), user(S)];
    assert_finds_s("the line is in another class", &files);

    let new = "export class S extends K {\n  static run() {}\n}\n";
    assert_finds_s("a static member", &[k_file(RUN), user(new)]);
}

#[test]
fn silent_when_the_class_is_fine() {
    for new in [
        "export abstract class S extends K {}\n",
        "export class S extends K {\n  run() {}\n}\n",
        "export class S extends K {\n  run = () => {};\n}\n",
        "export class S extends K {\n  get run() {\n    return 1;\n  }\n}\n",
        "export class S extends K {\n  constructor(public run: string) {\n    super();\n  }\n}\n",
        "export class S extends K {\n  declare run: string;\n}\n",
        "class B extends K {\n  run() {}\n}\nexport class S extends B {}\n",
        "abstract class B extends K {\n  run() {}\n}\nexport class S extends B {}\n",
        "abstract class B extends K {\n  run() {}\n}\nabstract class C extends B {}\nexport class S extends C {}\n",
    ] {
        assert_silent(new, &[k_file(RUN), user(new)]);
    }
    let optional = k_file("  abstract run?: string;\n");
    assert_silent("an optional member", &[optional, user(S)]);
}

#[test]
fn silent_when_errors_are_off() {
    for new in [
        format!("// @ts-ignore\n{S}"),
        format!("// @ts-expect-error\n{S}"),
    ] {
        assert_silent(&new, &[k_file(RUN), user(&new)]);
    }
    let head = format!("// @ts-nocheck\n{USER}");
    let files = [k_file(RUN), by_b("b.ts", &head, &format!("{head}{S}"))];
    assert_silent("@ts-nocheck", &files);
}

#[test]
fn silent_when_a_base_is_unknown() {
    let changed = |old: &str| by_a("a.ts", old, &with(old, "{\n", RUN));
    for (name, old) in [
        (
            "K extends a package's",
            format!(
                "import {{ P }} from \"p\";\n{}",
                K.replace("K {", "K extends P {")
            ),
        ),
        (
            "K extends a missing file's",
            format!(
                "import {{ P }} from \"./p\";\n{}",
                K.replace("K {", "K extends P {")
            ),
        ),
        (
            "K extends a mixin",
            format!(
                "import {{ mixin }} from \"./p\";\n{}",
                K.replace("K {", "K extends mixin(Object) {")
            ),
        ),
        ("K extends itself", K.replace("K {", "K extends K {")),
        ("a computed key", K.replace("z()", "[Symbol.iterator]()")),
        (
            "K is also an interface",
            format!("{K}\nexport interface K {{\n  y: string;\n}}\n"),
        ),
    ] {
        assert_silent(name, &[changed(&old), user(S)]);
    }
    for (name, head) in [
        (
            "another package",
            "import { K } from \"p\";\nexport type Z = K;\n",
        ),
        (
            "a file outside the merge",
            "import { K } from \"./p\";\nexport type Z = K;\n",
        ),
    ] {
        let files = [k_file(RUN), by_b("b.ts", head, &format!("{head}{S}"))];
        assert_silent(name, &files);
    }
    let mixin = "declare function mixin<T>(x: T): T;\nexport class S extends mixin(K) {}\n";
    assert_silent("S extends a mixin", &[k_file(RUN), user(mixin)]);
    let both = format!("{S}export interface S {{\n  run(): void;\n}}\n");
    assert_silent("S is also an interface", &[k_file(RUN), user(&both)]);
}

#[test]
fn silent_when_the_merge_did_not_break_it() {
    let files = [
        k_file(RUN),
        by_a("b.ts", USER, &format!("{USER}{S}")),
        by_b("c.ts", "export const c = 1;\n", "export const c = 2;\n"),
    ];
    assert_silent("one side did both", &files);

    let broken = format!("{USER}{S}");
    let old = with(K, "K {\n", RUN);
    let files = [
        also("a.ts", &old),
        by_b("b.ts", &broken, &format!("{broken}export const c = 2;\n")),
    ];
    assert_silent("broken in base", &files);
    assert_silent("abstract in base", &[also("a.ts", &old), user(S)]);

    // The side that adds the member breaks `S` itself.
    let files = [
        k_file(RUN),
        by_b("b.ts", &broken, &format!("{broken}export const c = 2;\n")),
    ];
    assert_silent("broken by the side that adds it", &files);
    let files = [
        k_file(RUN),
        by_b("b.ts", &broken, &broken.replace("class S", "class T")),
    ];
    assert_silent("broken by that side, and renamed", &files);

    let both = with(K, "K {\n", RUN);
    let files = [
        File {
            path: "a.ts",
            base: K.to_string(),
            a: format!("{both}export const c = 2;\n"),
            b: both,
        },
        user(S),
    ];
    assert_silent("both sides added the member", &files);
}
