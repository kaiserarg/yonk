//! [`deleted_methods`] in a merge that changed thousands of files: it reads
//! few of them, and answers as if it had read them all.

use super::*;

thread_local! {
    /// How many texts [`defined`] has parsed on this thread.
    pub(super) static PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| n.to_string()).collect()
}

#[test]
fn a_wide_merge_parses_few_files_for_a_common_name() {
    let user = |edit: &str| {
        format!(
            "// To add a shape, see keep().\nclass C {{\n  void F() {{\n    \
             var x = add(1);\n    use(add, {edit});\n  }}\n}}\n"
        )
    };
    let (old, new) = (user("1"), user("2"));
    let paths: Vec<String> = (0..300).map(|n| format!("src/F{n}.cs")).collect();
    let mut files: Vec<(&str, [&str; 3])> = paths
        .iter()
        .map(|path| (path.as_str(), [&*old, &*new, &*old]))
        .collect();
    let defines = "class R {\n  public int add(int id) { }\n}\n";
    files.push(("src/Z.cs", [defines; 3]));
    // The docs of every file mention `keep`.
    let calls = [set(&[]), set(&["add", "keep"])];
    PARSES.with(|n| n.set(0));
    assert_eq!(deleted_methods(&files, &calls), set(&[]));
    let parsed = PARSES.with(std::cell::Cell::get);
    assert_eq!(parsed, 1, "texts parsed");
    // A method that is gone is still found among them.
    files.pop();
    files.push(("src/Y.cs", [defines, "class R {\n}\n", defines]));
    assert_eq!(deleted_methods(&files, &calls), set(&["add"]));
}

/// [`deleted_methods`] as its comment says it, parsing every text.
fn deleted_by_parsing_all(
    files: &[(&str, [&str; 3])],
    calls: &[BTreeSet<String>; 2],
) -> BTreeSet<String> {
    let mut all = set(&[]);
    for (names, side) in calls.iter().zip([2, 1]) {
        let (mut gone, mut kept) = (set(&[]), set(&[]));
        for (path, versions) in files {
            let names_of = versions.map(|text| defined(path, text));
            let (Some(before), Some(after)) = (&names_of[0], &names_of[side]) else {
                continue;
            };
            for name in names {
                if before.get(name) == Some(&true) && after.get(name) != Some(&true) {
                    gone.insert(name.clone());
                }
                if after.contains_key(name) && names_of.iter().all(Option::is_some) {
                    kept.insert(name.clone());
                }
            }
        }
        all.extend(gone.difference(&kept).cloned());
    }
    all
}

#[test]
fn the_order_files_are_read_in_changes_no_answer() {
    let ts = [
        "",
        "class R {\n  drop(id) {}\n}\n",
        "class R {\n  drop(id) {}\n  keep() {}\n}\n",
        "// drop keep\nclass R {\n  f() { return drop(keep); }\n}\n",
        "export function drop(id) {}\nexport const keep = 1;\n",
        "class { drop( {{{\n",
    ];
    let cs = [
        "",
        "class R {\n  void drop(int id) { }\n}\n",
        "class R {\n  int drop;\n  void keep() { }\n}\n",
        "// drop\nclass keep {\n  int F() { return drop(1) + keep (2); }\n}\n",
        "class drop {\n  drop() { }\n}\n",
        "class { void drop( {{{\n",
    ];
    // A fixed walk through the combinations of three files.
    let mut seed = 7_u32;
    let mut pick = |n: usize| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 16) as usize % n
    };
    let calls = [set(&["drop", "keep"]), set(&["drop"])];
    let mut found = 0;
    for _ in 0..1500 {
        let (texts, paths) = match pick(2) {
            0 => (&ts, ["a.ts", "b.ts", "c.ts"]),
            _ => (&cs, ["a.cs", "b.cs", "c.cs"]),
        };
        let files = paths.map(|path| (path, [0; 3].map(|_| texts[pick(6)])));
        let got = deleted_methods(&files, &calls);
        assert_eq!(got, deleted_by_parsing_all(&files, &calls), "{files:?}");
        found += usize::from(!got.is_empty());
    }
    assert!(found > 100, "{found}");
}

#[test]
fn lost_names_do_not_depend_on_the_lines_both_sides_have() {
    // Long equal starts and ends, and edits that overlap or repeat them.
    let same = "the drop and keep\n".repeat(9);
    let mut texts = Vec::new();
    for start in ["", "drop ", "é drop\n", &same] {
        for middle in ["", "drop", "keep\n", "drop\nkeep\ndrop\n", "dropé\n", &same] {
            for end in ["", "\n", " drop", "\ndrop keep\n", &same] {
                texts.push(format!("{start}{middle}{end}"));
            }
        }
    }
    let names = set(&["drop", "keep", "dropé"]);
    for base in &texts {
        for side in &texts {
            let want = lost_by_counting_all(base, side, &names);
            assert_eq!(lost_names(base, side, &names), want, "{base:?} -> {side:?}");
        }
    }
}

/// What [`lost_names`] has to answer, counted over the whole texts.
fn lost_by_counting_all(base: &str, side: &str, names: &BTreeSet<String>) -> BTreeSet<String> {
    let count = |text: &str, name: &str| {
        let words = text.split(|c| !is_ident_char(c));
        words.filter(|word| *word == name).count()
    };
    let less = |n: &&String| count(side, n) < count(base, n);
    names.iter().filter(less).cloned().collect()
}

#[test]
fn texts_that_differ_inside_a_character_are_never_cut_there() {
    let names = set(&["drop", "é", "dropé"]);
    // More than the 64 bytes that are compared at once, without a line end.
    let long = "é".repeat(50);
    // Another character with the same last byte, or with the same first ones.
    let pairs = [
        ("é", "©"),
        ("é", "è"),
        ("€", "∬"),
        ("€", "₭"),
        ("😀", "🙀"),
        ("😀", "😁"),
        ("é", "婩"),
    ];
    for (one, other) in pairs {
        for start in ["", "x", "\n", "drop\n", &long, &format!("drop\n{long}")] {
            for end in ["", "x", "\n", "\ndrop\n", "\r\ndrop", &long] {
                let [a, b] = [one, other].map(|c| format!("{start}{c}{end}"));
                for (base, side) in [(&a, &b), (&b, &a), (&a, &a)] {
                    let want = lost_by_counting_all(base, side, &names);
                    assert_eq!(lost_names(base, side, &names), want, "{base:?} -> {side:?}");
                    // Also called alone: it takes identical texts too.
                    without_common_ends(base, side);
                }
            }
        }
    }
    assert_eq!(without_common_ends("é", "©"), ("é", "©"));
    assert_eq!(without_common_ends("a\né\nb", "a\n©\nb"), ("é", "©"));
    assert_eq!(without_common_ends("", ""), ("", ""));
    assert_eq!(without_common_ends("", "é\n"), ("", "é\n"));
    assert_eq!(without_common_ends("é\n", "é\n"), ("", ""));
    assert_eq!(without_common_ends("é", "é"), ("é", "é"));
    assert_eq!(lost_names("", "", &names), set(&[]));
    assert_eq!(lost_names("é", "", &names), set(&["é"]));
}

#[test]
fn lost_names_of_generated_texts_are_those_of_a_plain_count() {
    let names = set(&["drop", "é", "dropé", "婩"]);
    let pieces = [
        "drop", "drop ", "é", "©", "è", "€", "∬", "₭", "婩", "😀", "🙀", "😁", " ", "x", "\n",
        "\n", "\r\n", "\u{2028}",
    ];
    let mut seed = 11_u32;
    let mut pick = |n: usize| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 16) as usize % n
    };
    let mut found = 0;
    for _ in 0..5000 {
        let mut text = |most: usize| -> String {
            let len = pick(most + 1);
            (0..len).map(|_| pieces[pick(pieces.len())]).collect()
        };
        // Equal starts and ends of up to some 150 bytes around the edit.
        let (start, end) = (text(50), text(50));
        let [base, side] = [text(4), text(4)].map(|edit| format!("{start}{edit}{end}"));
        let want = lost_by_counting_all(&base, &side, &names);
        found += usize::from(!want.is_empty());
        assert_eq!(
            lost_names(&base, &side, &names),
            want,
            "{base:?} -> {side:?}"
        );
    }
    assert!(found > 500, "{found}");
}

#[test]
fn a_line_comment_defines_nothing() {
    for (text, want) in [
        ("// drop it", false),
        ("  /// That drop", false),
        ("x\r\n//! a drop(", false),
        ("// one\ndrop() {}", true),
        ("// one\rdrop() {}", true),
        ("// one\u{2028}drop() {}", true),
        ("// one\u{85}int drop() {}", true),
        // Not the whole line: unsure.
        ("x(); // drop", true),
        // An earlier line may have opened what ends here.
        ("// */ int drop() {}", true),
        ("// \"; int drop() {}", true),
        ("// `; function drop() {}", true),
        ("// '''; def drop(): pass", true),
    ] {
        assert_eq!(may_define(text, "drop"), want, "{text:?}");
    }
}

#[test]
fn a_definition_is_told_from_a_call() {
    for (text, want) in [
        ("  public void drop(int id)", true),
        ("def drop(self):", true),
        ("func (r *R) drop(id int)", true),
        ("List<T> drop<T>(T a)", true),
        ("int[] drop()", true),
        ("  drop(1);", false),
        ("x = drop(1)", false),
        ("x => drop(1)", false),
        ("return drop(1)", false),
        ("void drops(", false),
        ("void dropé(", false),
        ("a drop", false),
        ("// see drop()", false),
    ] {
        assert_eq!(looks_defined(text, "drop"), want, "{text:?}");
    }
}
