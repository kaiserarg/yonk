//! Replaying recorded refactors at merge time.
//!
//! When one side of a merge renamed a function or changed its signature
//! with `yonk refactor` (recorded as `Yonk-Refactor:` trailers, see
//! [`super::trailer`]), the other side may have added new callers of the old
//! form. Git and a plain entity merge keep those callers as written, which
//! leaves a broken reference. Replay rebases the other side onto the
//! refactor instead: before the merge, the operations one side recorded are
//! applied to the base and to the other side, so the merge sees the refactor
//! as already done everywhere and the new callers come out rewritten.
//!
//! ```text
//! base' = ours_ops(theirs_ops(base))
//! ours' = theirs_ops(ours)
//! theirs' = ours_ops(theirs)
//! merge(base', ours', theirs')
//! ```
//!
//! Applying an operation to the side that recorded it is a no-op (the old
//! name or old argument list is gone), so only the other side's code and the
//! common base change. When both sides recorded operations, the base must come
//! out the same whichever side's go first, so the answer doesn't depend on
//! which side is called ours. Each text is read with the manifests of its own
//! version of the repository ([`SideManifests`]), so a caller that imports
//! through a tsconfig path alias, a crate name from `Cargo.toml` or a Go
//! module path is rewritten as `yonk refactor` would have. Fallback is sacred: any refusal or error returns
//! `None` and the caller merges the original texts.

use super::{apply_to_file_in, Manifests, Op, SigChange};

/// The three texts to merge instead of the originals, and what was replayed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    pub base: String,
    pub ours: String,
    pub theirs: String,
    /// One summary per operation that changed ours or theirs.
    pub replayed: Vec<String>,
}

/// The manifests ([`Manifests`]) of the three versions of the repository
/// being merged. The default knows none: imports are then resolved by file
/// path alone.
#[derive(Debug, Default, Clone)]
pub struct SideManifests {
    pub base: Manifests,
    pub ours: Manifests,
    pub theirs: Manifests,
}

/// [`prepare_in`] without manifests.
pub fn prepare(
    path: &str,
    base: &str,
    ours: &str,
    theirs: &str,
    ours_ops: &[Op],
    theirs_ops: &[Op],
) -> Option<Prepared> {
    prepare_in(
        path,
        base,
        ours,
        theirs,
        ours_ops,
        theirs_ops,
        &SideManifests::default(),
    )
}

/// Prepare the merge of the file at repo-relative `path` given the
/// operations each side recorded since the merge base, oldest first.
/// `None` when nothing applies to this file, or when replay is unsafe (both
/// sides refactored the same function, one side's new parameter calls a
/// function the other refactored, or an operation refuses a version):
/// then merge the original texts. Each text's imports resolve through the
/// manifests of its own version (`manifests`).
pub fn prepare_in(
    path: &str,
    base: &str,
    ours: &str,
    theirs: &str,
    ours_ops: &[Op],
    theirs_ops: &[Op],
    manifests: &SideManifests,
) -> Option<Prepared> {
    if ours_ops.is_empty() && theirs_ops.is_empty() {
        return None;
    }
    if overlap(ours_ops, theirs_ops) {
        return None;
    }
    let m = manifests;
    let (ours2, from_theirs) = apply_all(theirs_ops, path, ours, &m.ours)?;
    let (theirs2, from_ours) = apply_all(ours_ops, path, theirs, &m.theirs)?;
    if from_theirs.is_empty() && from_ours.is_empty() {
        // Neither side's own code needs rewriting: a plain merge already
        // does the right thing, and the base needn't move.
        return None;
    }
    let rebased = |first: &[Op], second: &[Op]| {
        let (once, _) = apply_all(first, path, base, &m.base)?;
        Some(apply_all(second, path, &once, &m.base)?.0)
    };
    let base2 = rebased(theirs_ops, ours_ops)?;
    // One order can refuse where the other doesn't: removing an argument
    // may take a call along that the other side's operation can't rewrite.
    if !ours_ops.is_empty() && !theirs_ops.is_empty() && rebased(ours_ops, theirs_ops)? != base2 {
        return None;
    }
    let mut replayed = from_theirs;
    replayed.extend(from_ours);
    Some(Prepared {
        base: base2,
        ours: ours2,
        theirs: theirs2,
        replayed,
    })
}

/// Apply `ops` in order; the summaries of those that changed the text.
fn apply_all(
    ops: &[Op],
    path: &str,
    text: &str,
    manifests: &Manifests,
) -> Option<(String, Vec<String>)> {
    let mut cur = text.to_string();
    let mut changed = Vec::new();
    for op in ops {
        match apply_to_file_in(op, path, &cur, manifests) {
            Ok(Some(next)) => {
                cur = next;
                changed.push(op.summary());
            }
            Ok(None) => {}
            Err(_) => return None,
        }
    }
    Some((cur, changed))
}

/// Both sides refactored the same function, one side's new name is a name
/// the other side refactored, or a parameter or argument one side adds
/// mentions such a name: the order of the two can't be decided here, so
/// nothing is replayed.
fn overlap(a: &[Op], b: &[Op]) -> bool {
    let names = |ops: &[Op]| -> Vec<String> {
        ops.iter()
            .flat_map(|o| [o.symbol().to_string(), o.result_name().to_string()])
            .collect()
    };
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let (na, nb) = (names(a), names(b));
    na.iter().any(|n| nb.contains(n)) || mentions(a, &nb) || mentions(b, &na)
}

/// A parameter or argument that `ops` add contains one of `names` as a whole
/// word: replayed onto the other side's callers, `foo(g(1), 2)` would call `g`
/// as it was before that side refactored it. A word in a string counts too,
/// which only costs a replay.
fn mentions(ops: &[Op], names: &[String]) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let any = |text: &str| {
        text.split(|c| !word(c))
            .any(|w| names.iter().any(|n| n == w))
    };
    ops.iter().any(|op| match op {
        Op::Signature { changes, .. } => changes.iter().any(|c| match c {
            SigChange::Add { param, arg, .. } => any(param) || any(arg),
            // These insert no text, so they can't bring in an old call.
            // `RemoveRest` is replayed like `Remove`: arguments it drops
            // that call the other side's function are caught by comparing
            // the two orders on the base in `prepare_in`.
            SigChange::Remove { .. } | SigChange::RemoveRest { .. } | SigChange::Move { .. } => {
                false
            }
        }),
        Op::Rename { .. } => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{merge_files, MergeOptions, MergeOutcome};
    use std::path::Path;

    fn rename(file: &str, from: &str, to: &str) -> Op {
        Op::Rename {
            file: file.into(),
            symbol: from.into(),
            to: to.into(),
            via: Vec::new(),
        }
    }

    /// Merge with replay of `theirs_ops`, as the driver does.
    fn merged(path: &str, b: &str, o: &str, t: &str, theirs_ops: &[Op]) -> String {
        let p = prepare(path, b, o, t, &[], theirs_ops).expect("replay applies");
        match merge_files(
            Path::new(path),
            &p.base,
            &p.ours,
            &p.theirs,
            &MergeOptions::default(),
        )
        .expect("merges")
        {
            MergeOutcome::Clean(s) => s,
            MergeOutcome::Conflict { merged, .. } => panic!("conflict:\n{merged}"),
        }
    }

    /// The motivating case (bead yonk-0rbx), per language: theirs renames
    /// the helper and updates its callers; ours adds a new caller of the old
    /// name in the importing file. The merged importer calls the new name.
    #[test]
    fn rename_reaches_new_callers() {
        struct Case {
            def: &'static str,
            user: &'static str,
            base: &'static str,
            ours: &'static str,
            theirs: &'static str,
            want: &'static str,
        }
        let cases = [
            Case {
                def: "src/lib.ts",
                user: "src/app.ts",
                base: "import { foo } from './lib';\n\nexport function a() {\n  return foo(1);\n}\n",
                ours: "import { foo } from './lib';\n\nexport function a() {\n  return foo(1);\n}\n\nexport function b() {\n  return foo(2);\n}\n",
                theirs: "import { bar } from './lib';\n\nexport function a() {\n  return bar(1);\n}\n",
                want: "import { bar } from './lib';\n\nexport function a() {\n  return bar(1);\n}\n\nexport function b() {\n  return bar(2);\n}\n",
            },
            Case {
                def: "pkg/lib.py",
                user: "pkg/app.py",
                base: "from pkg.lib import foo\n\n\ndef a():\n    return foo(1)\n",
                ours: "from pkg.lib import foo\n\n\ndef a():\n    return foo(1)\n\n\ndef b():\n    return foo(2)\n",
                theirs: "from pkg.lib import bar\n\n\ndef a():\n    return bar(1)\n",
                want: "from pkg.lib import bar\n\n\ndef a():\n    return bar(1)\n\n\ndef b():\n    return bar(2)\n",
            },
            Case {
                def: "util/lib.go",
                user: "util/app.go",
                base: "package util\n\nfunc A() int {\n\treturn Foo(1)\n}\n",
                ours: "package util\n\nfunc A() int {\n\treturn Foo(1)\n}\n\nfunc B() int {\n\treturn Foo(2)\n}\n",
                theirs: "package util\n\nfunc A() int {\n\treturn Bar(1)\n}\n",
                want: "package util\n\nfunc A() int {\n\treturn Bar(1)\n}\n\nfunc B() int {\n\treturn Bar(2)\n}\n",
            },
            Case {
                def: "mycrate/src/lib.rs",
                user: "mycrate/src/app.rs",
                base: "use crate::foo;\n\npub fn a() -> i32 {\n    foo(1)\n}\n",
                ours: "use crate::foo;\n\npub fn a() -> i32 {\n    foo(1)\n}\n\npub fn b() -> i32 {\n    foo(2)\n}\n",
                theirs: "use crate::bar;\n\npub fn a() -> i32 {\n    bar(1)\n}\n",
                want: "use crate::bar;\n\npub fn a() -> i32 {\n    bar(1)\n}\n\npub fn b() -> i32 {\n    bar(2)\n}\n",
            },
        ];
        for c in &cases {
            let (from, to) = if c.def.ends_with(".go") {
                ("Foo", "Bar")
            } else {
                ("foo", "bar")
            };
            let got = merged(c.user, c.base, c.ours, c.theirs, &[rename(c.def, from, to)]);
            assert_eq!(got, c.want, "{}", c.user);
        }
    }

    /// Theirs renamed the function; ours changed its body. Without replay
    /// that's a delete-vs-modify conflict; with it, both changes land.
    #[test]
    fn rename_vs_body_edit_in_defining_file() {
        let base = "export function foo(x: number) {\n  return x;\n}\n";
        let ours = "export function foo(x: number) {\n  return x + 1;\n}\n";
        let theirs = "export function bar(x: number) {\n  return x;\n}\n";
        let got = merged(
            "lib.ts",
            base,
            ours,
            theirs,
            &[rename("lib.ts", "foo", "bar")],
        );
        assert_eq!(
            got,
            "export function bar(x: number) {\n  return x + 1;\n}\n"
        );
    }

    #[test]
    fn signature_change_reaches_new_callers() {
        let op = Op::Signature {
            file: "lib.ts".into(),
            symbol: "load".into(),
            changes: vec![SigChange::Add {
                index: 0,
                param: "ctx: Ctx".into(),
                arg: "ctx".into(),
            }],
            via: Vec::new(),
        };
        let base = "import { load } from './lib';\n\nexport function a(ctx: Ctx) {\n  return load(1);\n}\n";
        let ours = "import { load } from './lib';\n\nexport function a(ctx: Ctx) {\n  return load(1);\n}\n\nexport function b(ctx: Ctx) {\n  return load(2);\n}\n";
        let theirs = "import { load } from './lib';\n\nexport function a(ctx: Ctx) {\n  return load(ctx, 1);\n}\n";
        let got = merged("app.ts", base, ours, theirs, &[op]);
        assert!(got.contains("return load(ctx, 2);"), "{got}");
        assert!(got.contains("return load(ctx, 1);"), "{got}");
        assert!(!got.contains("load(ctx, ctx"), "{got}");
    }

    #[test]
    fn falls_back() {
        let base = "import { foo } from './lib';\nfoo();\n";
        let ours = "import { foo } from './lib';\nfoo();\nfoo();\n";
        let theirs = "import { bar } from './lib';\nbar();\n";
        // Nothing recorded, or the file is out of scope.
        assert!(prepare("app.ts", base, ours, theirs, &[], &[]).is_none());
        assert!(prepare(
            "app.ts",
            base,
            ours,
            theirs,
            &[],
            &[rename("other.ts", "foo", "bar")]
        )
        .is_none());
        // Ours binds the new name to something else: refuse, merge as before.
        let shadow = "import { foo } from './lib';\nconst bar = 1;\nfoo();\n";
        assert!(prepare(
            "app.ts",
            base,
            shadow,
            theirs,
            &[],
            &[rename("lib.ts", "foo", "bar")]
        )
        .is_none());
        // Both sides refactored the same function.
        assert!(prepare(
            "app.ts",
            base,
            ours,
            theirs,
            &[rename("lib.ts", "foo", "baz")],
            &[rename("lib.ts", "foo", "bar")]
        )
        .is_none());
        // Unparsable ours.
        assert!(prepare(
            "app.ts",
            base,
            "foo(((",
            theirs,
            &[],
            &[rename("lib.ts", "foo", "bar")]
        )
        .is_none());
    }

    /// Bead yonk-skgm: theirs renamed `foo` and the plan recorded the
    /// re-exporting module (a TS barrel, a Python `__init__.py`, a Rust
    /// `pub use`); ours added a caller that imports through it. Replay
    /// rewrites the new caller. An operation recorded without `via` (an
    /// older trailer) doesn't follow the barrel: nothing is replayed and the
    /// file merges as before, never half-renamed.
    #[test]
    fn rename_reaches_callers_through_a_reexport() {
        struct Case {
            def: &'static str,
            via: &'static str,
            user: &'static str,
            base: &'static str,
            ours: &'static str,
            theirs: &'static str,
            want: &'static str,
        }
        let cases = [
            Case {
                def: "src/lib.ts",
                via: "src/index.ts",
                user: "app.ts",
                base: "import { foo } from './src';\n\nexport function a() {\n  return foo(1);\n}\n",
                ours: "import { foo } from './src';\n\nexport function a() {\n  return foo(1);\n}\n\nexport function b() {\n  return foo(2);\n}\n",
                theirs: "import { bar } from './src';\n\nexport function a() {\n  return bar(1);\n}\n",
                want: "import { bar } from './src';\n\nexport function a() {\n  return bar(1);\n}\n\nexport function b() {\n  return bar(2);\n}\n",
            },
            Case {
                def: "pkg/lib.py",
                via: "pkg/__init__.py",
                user: "app.py",
                base: "import pkg\n\n\ndef a():\n    return pkg.foo(1)\n",
                ours: "import pkg\n\n\ndef a():\n    return pkg.foo(1)\n\n\ndef b():\n    return pkg.foo(2)\n",
                theirs: "import pkg\n\n\ndef a():\n    return pkg.bar(1)\n",
                want: "import pkg\n\n\ndef a():\n    return pkg.bar(1)\n\n\ndef b():\n    return pkg.bar(2)\n",
            },
            Case {
                def: "k/src/util.rs",
                via: "k/src/lib.rs",
                user: "k/tests/it.rs",
                base: "use k::foo;\n\nfn a() -> i32 {\n    foo(1)\n}\n",
                ours: "use k::foo;\n\nfn a() -> i32 {\n    foo(1)\n}\n\nfn b() -> i32 {\n    k::foo(2)\n}\n",
                theirs: "use k::bar;\n\nfn a() -> i32 {\n    bar(1)\n}\n",
                want: "use k::bar;\n\nfn a() -> i32 {\n    bar(1)\n}\n\nfn b() -> i32 {\n    k::bar(2)\n}\n",
            },
        ];
        for c in &cases {
            let bare = rename(c.def, "foo", "bar");
            let op = bare.clone().with_via(vec![c.via.to_string()]);
            let got = merged(c.user, c.base, c.ours, c.theirs, &[op]);
            assert_eq!(got, c.want, "{}", c.user);
            assert!(
                prepare(c.user, c.base, c.ours, c.theirs, &[], &[bare]).is_none(),
                "{}: replayed without via",
                c.user
            );
        }
    }

    fn signature(symbol: &str, changes: Vec<SigChange>) -> Op {
        Op::Signature {
            file: "lib.ts".into(),
            symbol: symbol.into(),
            changes,
            via: Vec::new(),
        }
    }

    fn add(param: &str, arg: &str) -> SigChange {
        SigChange::Add {
            index: 0,
            param: param.into(),
            arg: arg.into(),
        }
    }

    /// `prepare` for `app.ts` with either side as ours, which must agree;
    /// the texts as base, a, b.
    fn either_way(base: &str, a: &str, b: &str, a_op: &Op, b_op: &Op) -> Option<[String; 3]> {
        let (a_op, b_op) = (std::slice::from_ref(a_op), std::slice::from_ref(b_op));
        let p = prepare("app.ts", base, a, b, a_op, b_op).map(|p| [p.base, p.ours, p.theirs]);
        let q = prepare("app.ts", base, b, a, b_op, a_op).map(|p| [p.base, p.theirs, p.ours]);
        assert_eq!(p, q, "swapping the sides changes the answer");
        p
    }

    /// Bead yonk-6yrn1: one side adds a parameter to `foo` whose argument (or
    /// default) calls `g`, the other refactors `g` and adds a caller of
    /// `foo`. Replaying gave that caller the old `g(1)`, merged clean.
    #[test]
    fn added_argument_naming_the_other_sides_function_is_refused() {
        let base = "import { foo, g } from './lib';\nfoo(1);\n";
        let b = "import { foo, g } from './lib';\nfoo(1);\nfoo(2);\n";
        let renamed = "import { foo, h } from './lib';\nfoo(1);\nfoo(2);\n";
        for (change, arg) in [
            (add("p: number", "g(1)"), "g(1)"),
            (add("p = g(1)", "0"), "0"),
        ] {
            let a = format!("import {{ foo, g }} from './lib';\nfoo({arg}, 1);\n");
            let foo_op = signature("foo", vec![change]);
            let g = signature("g", vec![add("q: number", "9")]);
            assert_eq!(either_way(base, &a, b, &foo_op, &g), None);
            let g = rename("lib.ts", "g", "h");
            assert_eq!(either_way(base, &a, renamed, &foo_op, &g), None);
        }
        // Only whole words count: `gg` is not `g`.
        let a = "import { foo, g } from './lib';\nfoo(gg, 1);\n";
        let foo_op = signature("foo", vec![add("p: number", "gg")]);
        let g = signature("g", vec![add("q: number", "9")]);
        let [_, _, theirs] = either_way(base, a, b, &foo_op, &g).expect("replayed");
        assert!(theirs.ends_with("foo(gg, 1);\nfoo(gg, 2);\n"), "{theirs}");
    }

    /// Bead yonk-6yrn1: removing `foo`'s argument takes along a call to `bar`
    /// that can't be rewritten, so only one order of the two accepts the base.
    #[test]
    fn base_refused_in_one_order_is_refused_in_both() {
        let base = "import { foo, bar } from './lib';\nfoo(1, bar(...xs));\n";
        let a = "import { foo, bar } from './lib';\nfoo(1);\n";
        let b = "import { foo, bar } from './lib';\nfoo(1, bar(9, 2));\nfoo(3, 4);\n";
        let remove = SigChange::Remove {
            index: 1,
            name: None,
        };
        let foo_op = signature("foo", vec![remove]);
        let bar_op = signature("bar", vec![add("q: number", "9")]);
        assert_eq!(either_way(base, a, b, &foo_op, &bar_op), None);
    }

    fn remove_rest() -> Op {
        let change = SigChange::RemoveRest {
            index: 1,
            name: Some("rest".into()),
            first_arg: Some(1),
        };
        signature("foo", vec![change])
    }

    /// Bead yonk-rt7nj: theirs removed `...rest`; a caller ours added loses
    /// every argument it collected, not just the first.
    #[test]
    fn removed_rest_parameter_reaches_new_callers() {
        let base =
            "import { foo } from './lib';\n\nexport function a() {\n  return foo(1, 2);\n}\n";
        let theirs = base.replace("foo(1, 2)", "foo(1)");
        let ours = |call: &str| format!("{base}\nexport function b() {{\n  return {call};\n}}\n");
        let op = remove_rest();
        let got = merged(
            "app.ts",
            base,
            &ours("foo(3, 4, 5)"),
            &theirs,
            std::slice::from_ref(&op),
        );
        assert_eq!(got, ours("foo(3)").replace("foo(1, 2)", "foo(1)"));
        // A spread hides which arguments the parameter collects.
        let spread = ours("foo(3, ...xs)");
        assert_eq!(prepare("app.ts", base, &spread, &theirs, &[], &[op]), None);
    }

    /// Ours made `rest` an ordinary parameter: it isn't the one theirs removed.
    #[test]
    fn removed_rest_parameter_that_is_no_longer_one_is_refused() {
        let base = "export function foo(a: number, ...rest: number[]) {\n  return a;\n}\n";
        let ours = base.replace("...rest: number[]", "rest: number[]");
        let theirs = base.replace(", ...rest: number[]", "");
        let op = remove_rest();
        assert_eq!(prepare("lib.ts", base, &ours, &theirs, &[], &[op]), None);
    }

    /// As [`base_refused_in_one_order_is_refused_in_both`], for the
    /// arguments a rest parameter collects.
    #[test]
    fn dropped_rest_arguments_calling_the_other_sides_function() {
        let base = "import { foo, bar } from './lib';\nfoo(1, bar(...xs));\n";
        let a = "import { foo, bar } from './lib';\nfoo(1);\n";
        let b = "import { foo, bar } from './lib';\nfoo(1, bar(9, 2));\nfoo(3, 4, 5);\n";
        let bar_op = signature("bar", vec![add("q: number", "9")]);
        assert_eq!(either_way(base, a, b, &remove_rest(), &bar_op), None);
    }

    /// Independent operations of the two sides are both replayed.
    #[test]
    fn both_sides_refactor_different_functions() {
        let base = "import { foo, bar } from './lib';\nfoo(1);\nbar(1);\n";
        let a = "import { foo, bar } from './lib';\nfoo(0, 1);\nbar(1);\nbar(2);\n";
        let b = "import { foo, bar } from './lib';\nfoo(1);\nfoo(2);\nbar(9, 1);\n";
        let foo_op = signature("foo", vec![add("p: number", "0")]);
        let bar_op = signature("bar", vec![add("q: number", "9")]);
        let want = [
            "import { foo, bar } from './lib';\nfoo(0, 1);\nbar(9, 1);\n",
            "import { foo, bar } from './lib';\nfoo(0, 1);\nbar(9, 1);\nbar(9, 2);\n",
            "import { foo, bar } from './lib';\nfoo(0, 1);\nfoo(0, 2);\nbar(9, 1);\n",
        ];
        assert_eq!(
            either_way(base, a, b, &foo_op, &bar_op),
            Some(want.map(String::from))
        );
    }

    fn manifests(files: &[(&str, &str)]) -> Manifests {
        let files: Vec<crate::refactor::SourceFile> = files
            .iter()
            .map(|(path, text)| crate::refactor::SourceFile { path, text })
            .collect();
        Manifests::from_files(&files)
    }

    /// Bead yonk-ob79: the new caller on ours imports the renamed function
    /// through a manifest (a tsconfig path alias, a crate name from
    /// `Cargo.toml`, a Go module path). With each side's manifests, replay
    /// rewrites it; without them it is not followed and nothing is replayed
    /// (the old behaviour, which leaves the merge to `yonk check`).
    #[test]
    fn rename_reaches_callers_through_manifests() {
        struct Case {
            def: &'static str,
            from: &'static str,
            to: &'static str,
            /// Manifests and the other files of the repository.
            tree: &'static [(&'static str, &'static str)],
            user: &'static str,
            base: &'static str,
            ours: &'static str,
            theirs: &'static str,
            want: &'static str,
        }
        let cases = [
            Case {
                def: "src/lib.ts",
                from: "foo",
                to: "bar",
                tree: &[
                    (
                        "tsconfig.json",
                        r#"{ "compilerOptions": { "baseUrl": ".", "paths": { "@/*": ["src/*"] } } }"#,
                    ),
                    ("src/lib.ts", ""),
                    ("src/app/main.ts", ""),
                ],
                user: "src/app/main.ts",
                base: "import { foo } from '@/lib';\n\nexport function a() {\n  return foo(1);\n}\n",
                ours: "import { foo } from '@/lib';\n\nexport function a() {\n  return foo(1);\n}\n\nexport function b() {\n  return foo(2);\n}\n",
                theirs: "import { bar } from '@/lib';\n\nexport function a() {\n  return bar(1);\n}\n",
                want: "import { bar } from '@/lib';\n\nexport function a() {\n  return bar(1);\n}\n\nexport function b() {\n  return bar(2);\n}\n",
            },
            // yonk-unmr: the alias lives in the config `extends` names.
            Case {
                def: "src/lib.ts",
                from: "foo",
                to: "bar",
                tree: &[
                    ("tsconfig.json", r#"{ "extends": "./tsconfig.base.json" }"#),
                    (
                        "tsconfig.base.json",
                        r#"{ "compilerOptions": { "baseUrl": ".", "paths": { "~/*": ["src/*"] } } }"#,
                    ),
                    ("src/lib.ts", ""),
                    ("src/app/main.ts", ""),
                ],
                user: "src/app/main.ts",
                base: "import { foo } from '~/lib';\n\nexport function a() {\n  return foo(1);\n}\n",
                ours: "import { foo } from '~/lib';\n\nexport function a() {\n  return foo(1);\n}\n\nexport function b() {\n  return foo(2);\n}\n",
                theirs: "import { bar } from '~/lib';\n\nexport function a() {\n  return bar(1);\n}\n",
                want: "import { bar } from '~/lib';\n\nexport function a() {\n  return bar(1);\n}\n\nexport function b() {\n  return bar(2);\n}\n",
            },
            Case {
                def: "crates/core/src/m.rs",
                from: "foo",
                to: "bar",
                tree: &[(
                    "crates/core/Cargo.toml",
                    "[package]\nname = \"core-pkg\"\n[lib]\nname = \"fastcore\"\n",
                )],
                user: "crates/core/tests/t.rs",
                base: "use fastcore::m::foo;\n\nfn a() -> i32 {\n    foo(1)\n}\n",
                ours: "use fastcore::m::foo;\n\nfn a() -> i32 {\n    foo(1)\n}\n\nfn b() -> i32 {\n    fastcore::m::foo(2)\n}\n",
                theirs: "use fastcore::m::bar;\n\nfn a() -> i32 {\n    bar(1)\n}\n",
                want: "use fastcore::m::bar;\n\nfn a() -> i32 {\n    bar(1)\n}\n\nfn b() -> i32 {\n    fastcore::m::bar(2)\n}\n",
            },
            Case {
                def: "m.go",
                from: "Fetch",
                to: "Get",
                tree: &[("go.mod", "module example.com/m\n\ngo 1.22\n")],
                user: "cmd/a/main.go",
                base: "package main\n\nimport \"example.com/m\"\n\nfunc A() {\n\tm.Fetch()\n}\n",
                ours: "package main\n\nimport \"example.com/m\"\n\nfunc A() {\n\tm.Fetch()\n}\n\nfunc B() {\n\tm.Fetch()\n}\n",
                theirs: "package main\n\nimport \"example.com/m\"\n\nfunc A() {\n\tm.Get()\n}\n",
                want: "package main\n\nimport \"example.com/m\"\n\nfunc A() {\n\tm.Get()\n}\n\nfunc B() {\n\tm.Get()\n}\n",
            },
        ];
        for c in &cases {
            let op = rename(c.def, c.from, c.to);
            let tree = manifests(c.tree);
            let sides = SideManifests {
                base: tree.clone(),
                ours: tree.clone(),
                theirs: tree,
            };
            let p = prepare_in(
                c.user,
                c.base,
                c.ours,
                c.theirs,
                &[],
                std::slice::from_ref(&op),
                &sides,
            )
            .unwrap_or_else(|| panic!("{}: nothing replayed", c.user));
            let got = match merge_files(
                Path::new(c.user),
                &p.base,
                &p.ours,
                &p.theirs,
                &MergeOptions::default(),
            )
            .expect("merges")
            {
                MergeOutcome::Clean(s) => s,
                MergeOutcome::Conflict { merged, .. } => panic!("{}: conflict:\n{merged}", c.user),
            };
            assert_eq!(got, c.want, "{}", c.user);
            // Without manifests the import is not followed.
            assert!(
                prepare(c.user, c.base, c.ours, c.theirs, &[], &[op]).is_none(),
                "{}: replayed without manifests",
                c.user
            );
        }
    }

    /// Each side's text is read with its own manifests: ours added the
    /// alias (and the caller through it), so ours' tsconfig resolves it even
    /// though base and theirs have none.
    #[test]
    fn each_side_uses_its_own_manifests() {
        let base = "export function a() {\n  return 1;\n}\n";
        let ours = "import { foo } from '@/lib';\n\nexport function a() {\n  return 1;\n}\n\nexport function b() {\n  return foo(2);\n}\n";
        let theirs = "export function a() {\n  return 2;\n}\n";
        let op = rename("src/lib.ts", "foo", "bar");
        let with_alias = manifests(&[
            (
                "tsconfig.json",
                r#"{ "compilerOptions": { "paths": { "@/*": ["./src/*"] } } }"#,
            ),
            ("src/lib.ts", ""),
        ]);
        let plain = manifests(&[("src/lib.ts", "")]);
        let sides = |ours: &Manifests| SideManifests {
            base: plain.clone(),
            ours: ours.clone(),
            theirs: plain.clone(),
        };
        let p = prepare_in(
            "src/main.ts",
            base,
            ours,
            theirs,
            &[],
            std::slice::from_ref(&op),
            &sides(&with_alias),
        )
        .expect("replayed with ours' tsconfig");
        assert!(
            p.ours.contains("import { bar } from '@/lib';"),
            "{}",
            p.ours
        );
        assert!(p.ours.contains("return bar(2);"), "{}", p.ours);
        assert_eq!(p.theirs, theirs);
        assert_eq!(p.base, base);
        // Ours' tree without the alias: not followed.
        assert!(prepare_in(
            "src/main.ts",
            base,
            ours,
            theirs,
            &[],
            &[op],
            &sides(&plain)
        )
        .is_none());
    }

    /// With `go.mod` known, a package of another module that happens to
    /// share the directory name (`github.com/other/util` vs local `util/`) is
    /// not this package: its calls are left alone. Without it, the suffix
    /// rule would have rewritten them.
    #[test]
    fn go_mod_keeps_other_modules_out_of_replay() {
        let op = rename("util/util.go", "Fetch", "Get");
        let base =
            "package main\n\nimport \"github.com/other/util\"\n\nfunc A() {\n\tutil.Fetch()\n}\n";
        let ours = "package main\n\nimport \"github.com/other/util\"\n\nfunc A() {\n\tutil.Fetch()\n}\n\nfunc B() {\n\tutil.Fetch()\n}\n";
        let theirs = "package main\n\nimport \"github.com/other/util\"\n\n// A calls util.\nfunc A() {\n\tutil.Fetch()\n}\n";
        let tree = manifests(&[("go.mod", "module example.com/m\n")]);
        let sides = SideManifests {
            base: tree.clone(),
            ours: tree.clone(),
            theirs: tree,
        };
        assert!(prepare_in(
            "cmd/main.go",
            base,
            ours,
            theirs,
            &[],
            std::slice::from_ref(&op),
            &sides
        )
        .is_none());
        assert!(prepare("cmd/main.go", base, ours, theirs, &[], &[op]).is_some());
    }
}
