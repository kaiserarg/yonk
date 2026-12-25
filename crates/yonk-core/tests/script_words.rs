//! A `package.json` script both sides changed merges word by word when they
//! changed different words (bead yonk-cw5k9.20). Whatever could be read two
//! ways stays a conflict. Every case runs with the sides both ways round.

use yonk_core::structured::json::{clashes, merge_config, Clash};
use yonk_core::structured::{self, Format, Structured};

/// A `package.json` with these scripts.
fn package(scripts: &[(&str, &str)]) -> String {
    let lines: Vec<String> = scripts
        .iter()
        .map(|(name, command)| format!("    \"{name}\": \"{command}\""))
        .collect();
    format!(
        "{{\n  \"name\": \"demo\",\n  \"scripts\": {{\n{}\n  }}\n}}\n",
        lines.join(",\n")
    )
}

fn one(command: &str) -> String {
    package(&[("test", command)])
}

fn merge(base: &str, ours: &str, theirs: &str) -> Structured {
    structured::merge(Format::Json, base, ours, theirs)
}

/// `test` merges to `ours_first`, and to `theirs_first` with the sides swapped.
#[track_caller]
fn clean_ordered(base: &str, ours: &str, theirs: &str, ours_first: &str, theirs_first: &str) {
    let [b, o, t] = [base, ours, theirs].map(one);
    assert_eq!(merge(&b, &o, &t), Structured::Clean(one(ours_first)));
    assert_eq!(merge(&b, &t, &o), Structured::Clean(one(theirs_first)));
}

#[track_caller]
fn clean(base: &str, ours: &str, theirs: &str, want: &str) {
    clean_ordered(base, ours, theirs, want, want);
}

#[track_caller]
fn conflict(base: &str, ours: &str, theirs: &str) {
    let [b, o, t] = [base, ours, theirs].map(one);
    let want = Structured::conflict_on("scripts.test");
    assert_eq!(merge(&b, &o, &t), want, "{ours} <- {theirs}");
    assert_eq!(merge(&b, &t, &o), want, "{theirs} <- {ours}");
}

#[test]
fn files_added_at_different_places_of_a_list() {
    clean(
        "runner run core lib/a.test.ts lib/c.test.ts ui/x.test.tsx --config runner.config.ts",
        "runner run core lib/a.test.ts lib/b.test.ts lib/c.test.ts ui/x.test.tsx --config runner.config.ts",
        "runner run core lib/a.test.ts lib/c.test.ts ui/x.test.tsx ui/y.test.tsx --config runner.config.ts",
        "runner run core lib/a.test.ts lib/b.test.ts lib/c.test.ts ui/x.test.tsx ui/y.test.tsx --config runner.config.ts",
    );
}

#[test]
fn files_added_at_the_same_place_of_a_list_are_both_kept() {
    clean_ordered(
        "runner a.test.ts z.test.ts",
        "runner a.test.ts b.test.ts z.test.ts",
        "runner a.test.ts c.test.ts z.test.ts",
        "runner a.test.ts b.test.ts c.test.ts z.test.ts",
        "runner a.test.ts c.test.ts b.test.ts z.test.ts",
    );
}

#[test]
fn different_words_changed() {
    clean(
        "lint src lib tools",
        "lint source lib tools",
        "lint src lib scripts",
        "lint source lib scripts",
    );
}

#[test]
fn appended_commands_and_new_scripts_are_all_kept() {
    // Not in sorted order, so new scripts stay where they were added.
    let base = package(&[
        ("test", "npm run test:a && npm run test:b"),
        ("build", "npm run -C pkg/a build && npm run -C pkg/b build"),
        ("test:b", "npm run -C pkg/b test"),
    ]);
    let side = |names: &[&str]| {
        let chain = |f: &dyn Fn(&str) -> String| -> String {
            ["a", "b"]
                .iter()
                .chain(names)
                .map(|n| f(n))
                .collect::<Vec<_>>()
                .join(" && ")
        };
        let build = chain(&|n| format!("npm run -C pkg/{n} build"));
        let test = chain(&|n| format!("npm run test:{n}"));
        let own: Vec<(String, String)> = ["b"]
            .iter()
            .chain(names)
            .map(|n| (format!("test:{n}"), format!("npm run -C pkg/{n} test")))
            .collect();
        let mut scripts = vec![("test", test.as_str()), ("build", build.as_str())];
        scripts.extend(own.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        package(&scripts)
    };
    let (o, t) = (side(&["c"]), side(&["d"]));
    assert_eq!(merge(&base, &o, &t), Structured::Clean(side(&["c", "d"])));
    assert_eq!(merge(&base, &t, &o), Structured::Clean(side(&["d", "c"])));
}

#[test]
fn a_command_added_and_an_earlier_word_changed() {
    clean(
        "lint src lib && check all",
        "lint source lib && check all",
        "lint src lib && check all && pack",
        "lint source lib && check all && pack",
    );
}

#[test]
fn a_command_added_first_and_another_removed() {
    clean(
        "clean && build && pack",
        "prepare && clean && build && pack",
        "clean && build",
        "prepare && clean && build",
    );
}

#[test]
fn the_same_edit_on_both_sides_is_made_once() {
    clean(
        "lint src && check",
        "lint src lib && check",
        "lint src lib && check && pack",
        "lint src lib && check && pack",
    );
}

#[test]
fn the_same_word_or_touching_words_changed() {
    for (base, ours, theirs) in [
        ("lint src lib", "lint app lib", "lint web lib"),
        ("lint src lib", "lint app lib", "lint src web"),
        ("lint src lib", "lint app lib", "lint src x lib"),
        ("lint src lib", "lint lib", "lint app lib"),
        // Both add a word at one place, and not both are paths of a list.
        ("lint src", "lint src lib", "lint src web"),
        ("lint a.ts b.ts", "lint a.ts b.ts c.ts", "lint a.ts b.ts web"),
        ("lint a.ts b.ts", "lint a.ts b.ts c.ts", "lint a.ts b.ts c.md"),
        ("lint a.ts", "lint a.ts b.ts", "lint a.ts c.ts"),
    ] {
        conflict(base, ours, theirs);
    }
}

#[test]
fn an_option_and_its_value() {
    for (base, ours, theirs) in [
        ("lint --out a src", "lint --dir a src", "lint --out b src"),
        // The words after an option may all be its values.
        ("lint --only a b c", "lint --skip a b c", "lint --only a b d"),
        ("lint a b c", "lint --skip a b c", "lint a b d"),
        ("lint --only a b c", "lint a b c", "lint --only a b d"),
        ("lint x a b c", "lint x -- a b c", "lint x a b d"),
        // The first path is the option's value.
        ("lint a.ts b.ts --out", "lint a.ts b.ts --out c.ts", "lint a.ts b.ts --out d.ts"),
    ] {
        conflict(base, ours, theirs);
    }
}

#[test]
fn the_same_option_or_word_added_twice() {
    for (ours, theirs) in [
        ("lint --out a src lib web", "lint src lib web --out b"),
        ("lint --out=a src lib web", "lint src lib web --out=b"),
        ("lint --color=1 src lib web", "lint src lib web --no-color"),
        ("lint -o=a src lib web", "lint src lib web --out=b"),
        ("lint x.ts src lib web", "lint src lib web ./x.ts"),
    ] {
        conflict("lint src lib web", ours, theirs);
    }
    // A value attached to a short option, and one name spelled two ways.
    for (base, ours, theirs) in [
        ("make -k a b", "make -j8 -k a b", "make -k a b -j4"),
        ("make -k a b", "make -sj8 -k a b", "make -k a b -j4"),
        ("gcc -c a.c b.c", "gcc -O2 -c a.c b.c", "gcc -c a.c b.c -O3"),
        ("head -q a b", "head -5 -q a b", "head -q a b -10"),
        (
            "vitest --run a b",
            "vitest --maxWorkers=2 --run a b",
            "vitest --run a b --max-workers=4",
        ),
        (
            "tsc --run a b",
            "tsc --noEmit=true --run a b",
            "tsc --run a b --no-emit",
        ),
        // `-n` may be short for `--node`, and `-c` for `--no-color`.
        ("lint --run a b", "lint --node=1 --run a b", "lint --run a b -n"),
        ("lint --run a b", "lint --no-color=1 --run a b", "lint --run a b -c"),
    ] {
        conflict(base, ours, theirs);
    }
}

#[test]
fn different_short_options_added() {
    clean(
        "make -k a b",
        "make -s -k a b",
        "make -k a b -i",
        "make -s -k a b -i",
    );
}

#[test]
fn a_command_added_next_to_an_edited_word() {
    conflict("lint src && check", "lint src && check --all", "lint src && check && pack");
    conflict("lint src && check", "lint lib && check", "lint src && pack && check");
}

#[test]
fn a_command_removed_and_edited() {
    conflict("lint && check a b && pack", "lint && pack", "lint && check z b && pack");
    // Three commands became one: which one is it?
    conflict("a && b && c && d", "a && x && d", "a && b && c && d && e");
}

#[test]
fn the_same_new_command_with_other_arguments() {
    conflict("lint", "lint && pack", "lint && pack --all");
    conflict("lint && check", "lint && check && pack", "pack && lint && check");
    // At different places.
    conflict("a && b", "pack && a && b", "a && b && pack --all");
    conflict("a && b", "pack src && a && b", "a && b && pack --all src");
    // Edited into it.
    conflict("a && b", "pack && b", "a && pack --all");
    conflict("a && b", "pack && b", "a && b && pack --all");
}

#[test]
fn different_commands_added_at_different_places() {
    clean(
        "a && b",
        "pack && a && b",
        "a && b && ship",
        "pack && a && b && ship",
    );
    // The same program with other arguments is another command.
    clean(
        "a && b",
        "npm run test:c && a && b",
        "a && b && npm run test:d",
        "npm run test:c && a && b && npm run test:d",
    );
}

#[test]
fn text_the_split_could_cut() {
    for quoted in [
        "say 'a b'",
        "say \\\"a b\\\"",
        "say a | tee",
        "say a || tee",
        "say a; tee",
        "say $(a b)",
        "say `a b`",
        "(say a)",
        "say a & tee",
        "say a > b",
        "say $A",
        "say  a",
        "say a &&",
        "say é",
    ] {
        let script = |s: &str| format!("lint {s} && {quoted}");
        conflict(&script("src lib web"), &script("app lib web"), &script("src lib www"));
    }
}

#[test]
fn a_command_that_changes_the_shell() {
    conflict("lint", "lint && cd pkg && check", "lint && pack");
    conflict("lint", "lint && MODE=x", "lint && pack");
    conflict("cd a && lint x", "cd b && lint x", "cd a && lint x && pack");
    // One already there is the same for both sides.
    clean_ordered(
        "cd a && lint",
        "cd a && lint && pack",
        "cd a && lint && check",
        "cd a && lint && pack && check",
        "cd a && lint && check && pack",
    );
}

#[test]
fn the_program_changed() {
    conflict("jest src lib", "vitest src lib", "jest src lib --ci");
    conflict("A=1 jest src lib", "A=1 vitest src lib", "A=1 jest src lib --ci");
    conflict("npx jest src lib", "npx vitest src lib", "npx jest src lib --ci");
    conflict("dotenv jest src lib", "dotenv vitest src lib", "dotenv jest src lib --ci");
}

#[test]
fn moved_or_repeated_words() {
    conflict("lint a b c d", "lint b a c d", "lint a b c e");
    conflict("lint a x a d", "lint b x a d", "lint a x a e");
    conflict("a && b && c", "b && a && c", "a && b && c && d");
}

/// The other side's edit must never land on another command than its own.
#[test]
fn a_command_both_moved_and_edited() {
    for (base, ours, theirs) in [
        // Swapped, and both edited.
        (
            "tsc --project a --noEmit && tsc --project b --noEmit",
            "tsc --project b --noEmit --strict && tsc --project a --strict --noEmit",
            "tsc --project a --noEmit && tsc --project b --noEmit --pretty",
        ),
        // The first dropped, the second edited, a third added.
        (
            "tsc -p a --noEmit && tsc -p b --noEmit",
            "tsc -p b --noEmit --strict && tsc -p c --noEmit",
            "tsc -p a --noEmit && tsc -p b --noEmit --declaration",
        ),
        // Swapped around a command that stays.
        (
            "tsc -p a --noEmit && clean && tsc -p b --noEmit",
            "tsc -p b --noEmit --strict && clean && tsc -p a --strict --noEmit",
            "tsc -p a --noEmit && clean && tsc -p b --noEmit --pretty",
        ),
        (
            "lint a x && clean && check b y",
            "check c y && clean && lint d x",
            "lint a x && clean && check b y --all",
        ),
        // Moved behind it, with a new command in its old place.
        (
            "tsc -p a --noEmit && clean",
            "tsc -p c --noEmit && clean && tsc -p a --noEmit --strict",
            "tsc -p a --noEmit --pretty && clean",
        ),
        // Moved in front of it, over a command that went.
        (
            "tsc -p a --noEmit && clean && tsc -p b --noEmit",
            "tsc -p b --noEmit --strict && clean",
            "tsc -p a --noEmit --pretty && clean && tsc -p b --noEmit",
        ),
    ] {
        conflict(base, ours, theirs);
    }
}

#[test]
fn strings_that_are_not_top_level_scripts() {
    let (b, o, t) = ("lint src lib web", "lint app lib web", "lint src lib www");
    let other = |s: &str| format!("{{\n  \"config\": {{\n    \"test\": \"{s}\"\n  }}\n}}\n");
    let nested = |s: &str| {
        format!("{{\n  \"x\": {{\n    \"scripts\": {{\n      \"test\": \"{s}\"\n    }}\n  }}\n}}\n")
    };
    let inline = |s: &str| format!("{{\n  \"scripts\": {{ \"test\": \"{s}\" }}\n}}\n");
    let root = |s: &str| format!("{{\n  \"test\": \"{s}\"\n}}\n");
    let shapes: [&dyn Fn(&str) -> String; 4] = [&other, &nested, &inline, &root];
    for doc in shapes {
        assert!(merge(&doc(b), &doc(o), &doc(t)).is_conflict(), "{}", doc(b));
        assert!(merge(&doc(b), &doc(t), &doc(o)).is_conflict(), "{}", doc(b));
    }
    // The same strings do merge in `scripts`, but only in a `package.json`.
    clean(b, o, t, "lint app lib www");
    assert!(merge_config(&one(b), &one(o), &one(t)).is_conflict());
}

#[test]
fn a_script_added_twice_or_removed() {
    let base = package(&[("build", "x")]);
    let with = |s: &str| package(&[("build", "x"), ("test", s)]);
    let (o, t) = (with("lint a b c"), with("lint a b d"));
    assert!(merge(&base, &o, &t).is_conflict());
    assert!(merge(&base, &t, &o).is_conflict());
    assert!(merge(&o, &base, &t).is_conflict());
    assert!(merge(&o, &t, &base).is_conflict());
}

#[test]
fn clashes_reports_a_merged_script_as_settled() {
    let doc = |test: &str, lint: &str| package(&[("test", test), ("lint", lint)]);
    let got = clashes(
        &doc("run a b c", "lint a"),
        &doc("run x b c", "lint b"),
        &doc("run a b y", "lint c"),
    );
    let clash = |key: &str, settled| Clash {
        key: key.to_owned(),
        settled,
    };
    assert_eq!(
        got,
        Some(vec![clash("scripts.test", true), clash("scripts.lint", false)])
    );
}

#[test]
fn odd_scripts_do_not_panic() {
    let odd = [
        "", " ", "&&", "a &&", "&& a", "é ü", "a", "a && b", "--", "=", "- -", "/ . ./", "-", "--no",
        "--=", "-é", "a -5 -x", "a b", "a - b", "a b --", "a --no b", "a b --=",
    ];
    for b in odd {
        for o in odd {
            for t in odd {
                merge(&one(b), &one(o), &one(t));
            }
        }
    }
}
