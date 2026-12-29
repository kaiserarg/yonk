//! New keys in a literal whose other lines `gofmt` moved to another column,
//! and in a TypeScript registry below other code (bead yonk-cw5k9.4).

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

fn merge(file: &str, texts: [&str; 3], diff: DiffAlgorithm) -> MergeOutcome {
    let [base, ours, theirs] = texts;
    let mut opts = MergeOptions::default();
    opts.line.diff_algorithm = diff;
    merge_files(Path::new(file), base, ours, theirs, &opts).expect("merge never errors")
}

/// Merge in both side orders, with the default diff and with the merge
/// driver's (histogram). `check` gets whether the sides are swapped.
fn each_way(
    file: &str,
    [base, ours, theirs]: [&str; 3],
    mut check: impl FnMut(bool, MergeOutcome),
) {
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for (swapped, texts) in [(false, [base, ours, theirs]), (true, [base, theirs, ours])] {
            check(swapped, merge(file, texts, diff));
        }
    }
}

/// `want` is the result as is and with the sides swapped.
fn assert_clean_as(file: &str, name: &str, texts: [&str; 3], want: [&str; 2]) {
    each_way(file, texts, |swapped, got| match got {
        MergeOutcome::Clean(text) => {
            assert_eq!(text, want[usize::from(swapped)], "{name}, {swapped}");
        }
        MergeOutcome::Conflict { merged, .. } => panic!("{name}, {swapped} conflicts:\n{merged}"),
    });
}

fn assert_clean(file: &str, name: &str, texts: [&str; 3], want: &str) {
    assert_clean_as(file, name, texts, [want, want]);
}

fn assert_conflict(file: &str, name: &str, texts: [&str; 3]) {
    each_way(file, texts, |swapped, got| match got {
        MergeOutcome::Clean(text) => panic!("{name}, {swapped} merges clean:\n{text}"),
        MergeOutcome::Conflict { conflicts, .. } => assert!(conflicts > 0, "{name}, {swapped}"),
    });
}

const FUNCTION: &str = "package a\n\nfunc Send(id int) Event {\n\treturn Event{\n$\t}\n}\n";
const METHOD: &str = "package a\n\ntype S struct{}\n\nfunc (s *S) Send(id int) {\n\te := Event{\n$\t}\n\ts.put(&e)\n}\n";
const TABLE: &str =
    "package a\n\nfunc table() map[string]int {\n\treturn map[string]int{\n$\t}\n}\n";
const CLOSURE: &str = "package a\n\nvar table = once(func() map[string][]string {\n\treturn map[string][]string{\n$\t}\n})\n";

/// `shell` with `entries`, one `key value` a line, padded as `gofmt` does.
fn go(shell: &str, entries: &[(&str, &str)]) -> String {
    let widest = entries.iter().map(|(k, _)| k.chars().count()).max();
    let lines: String = entries
        .iter()
        .map(|(key, value)| {
            let pad = widest.unwrap_or(0) - key.chars().count() + 1;
            format!("\t\t{key}:{:pad$}{value},\n", "")
        })
        .collect();
    shell.replace('$', &lines)
}

type Entries<'a> = &'a [(&'a str, &'a str)];

const BASE: Entries = &[
    ("Kind", "sent"),
    ("Shard", "1"),
    ("Run", "\"r  1\""),
    ("Task", "id"),
];

#[test]
fn realigned_struct_literals_merge() {
    let cases: &[(&str, Entries, Entries, Entries)] = &[
        (
            "one side realigns, the other adds a short key elsewhere",
            &[
                ("Kind", "sent"),
                ("Shard", "1"),
                ("Run", "\"r  1\""),
                ("Task", "id"),
                ("TargetCluster", "\"west\""),
            ],
            &[
                ("Kind", "sent"),
                ("Zone", "3"),
                ("Shard", "1"),
                ("Run", "\"r  1\""),
                ("Task", "id"),
            ],
            &[
                ("Kind", "sent"),
                ("Zone", "3"),
                ("Shard", "1"),
                ("Run", "\"r  1\""),
                ("Task", "id"),
                ("TargetCluster", "\"west\""),
            ],
        ),
        (
            "both realign, to different columns",
            &[
                ("Kind", "sent"),
                ("Shard", "1"),
                ("Run", "\"r  1\""),
                ("Task", "id"),
                ("TargetCluster", "west()"),
                ("Priority", "2"),
            ],
            &[
                ("Kind", "sent"),
                ("Shard", "1"),
                ("Run", "\"r  1\""),
                ("SourceShard", "east()"),
                ("Task", "id"),
            ],
            &[
                ("Kind", "sent"),
                ("Shard", "1"),
                ("Run", "\"r  1\""),
                ("SourceShard", "east()"),
                ("Task", "id"),
                ("TargetCluster", "west()"),
                ("Priority", "2"),
            ],
        ),
        (
            "one side edits a value, the other realigns",
            &[
                ("Kind", "sent"),
                ("Shard", "2"),
                ("Run", "\"r  1\""),
                ("Task", "id"),
            ],
            &[
                ("Kind", "sent"),
                ("Shard", "1"),
                ("Run", "\"r  1\""),
                ("Task", "id"),
                ("TargetCluster", "\"west\""),
            ],
            &[
                ("Kind", "sent"),
                ("Shard", "2"),
                ("Run", "\"r  1\""),
                ("Task", "id"),
                ("TargetCluster", "\"west\""),
            ],
        ),
        (
            "both add one key and value, one adds another too",
            &[
                ("Kind", "sent"),
                ("Shard", "1"),
                ("Run", "\"r  1\""),
                ("Task", "id"),
                ("Attempt", "7"),
            ],
            &[
                ("Kind", "sent"),
                ("TargetCluster", "\"west\""),
                ("Shard", "1"),
                ("Run", "\"r  1\""),
                ("Task", "id"),
                ("Attempt", "7"),
            ],
            &[
                ("Kind", "sent"),
                ("TargetCluster", "\"west\""),
                ("Shard", "1"),
                ("Run", "\"r  1\""),
                ("Task", "id"),
                ("Attempt", "7"),
            ],
        ),
    ];
    for shell in [FUNCTION, METHOD] {
        for (name, ours, theirs, want) in cases {
            let [b, o, t, want] = [BASE, ours, theirs, want].map(|e| go(shell, e));
            assert_clean("a.go", name, [&b, &o, &t], &want);
            let [b, o, t, want] = [b, o, t, want].map(|s| s.replace('\n', "\r\n"));
            assert_clean("a.go", &format!("{name}, CRLF"), [&b, &o, &t], &want);
        }
    }
}

#[test]
fn string_keys_added_at_one_place_go_ours_first() {
    let base: Entries = &[("\"a\"", "{\"x\"}"), ("\"é\"", "{\"y\"}")];
    let ours: Entries = &[
        ("\"a\"", "{\"x\"}"),
        ("\"é\"", "{\"y\"}"),
        ("\"errorCtor\"", "{\"isError\"}"),
    ];
    let theirs: Entries = &[
        ("\"a\"", "{\"x\"}"),
        ("\"é\"", "{\"y\"}"),
        ("\"date\"", "{\"toTemporal\"}"),
    ];
    for shell in [CLOSURE, TABLE] {
        let [b, o, t] = [base, ours, theirs].map(|e| go(shell, e));
        let both = [
            go(shell, &[ours, &theirs[2..]].concat()),
            go(shell, &[theirs, &ours[2..]].concat()),
        ];
        assert_clean_as("a.go", shell, [&b, &o, &t], [&both[0], &both[1]]);
    }
}

#[test]
fn doubtful_go_literals_conflict() {
    // The name, the shell, and the entries of base, ours and theirs.
    let cases: &[(&str, &str, [Entries; 3])] = &[
        (
            "one key, two values",
            FUNCTION,
            [
                BASE,
                &[
                    ("Kind", "sent"),
                    ("Shard", "1"),
                    ("Run", "\"r  1\""),
                    ("Task", "id"),
                    ("TargetCluster", "1"),
                ],
                &[
                    ("Kind", "sent"),
                    ("Shard", "1"),
                    ("Run", "\"r  1\""),
                    ("Task", "id"),
                    ("TargetCluster", "2"),
                ],
            ],
        ),
        (
            "one key, two values, at two places",
            FUNCTION,
            [
                BASE,
                &[
                    ("Kind", "sent"),
                    ("TargetCluster", "1"),
                    ("Shard", "1"),
                    ("Run", "\"r  1\""),
                    ("Task", "id"),
                ],
                &[
                    ("Kind", "sent"),
                    ("Shard", "1"),
                    ("Run", "\"r  1\""),
                    ("Task", "id"),
                    ("TargetCluster", "2"),
                ],
            ],
        ),
        (
            "one side removes the key the other edits",
            FUNCTION,
            [
                BASE,
                &[
                    ("Kind", "sent"),
                    ("Run", "\"r  1\""),
                    ("Task", "id"),
                    ("TargetCluster", "1"),
                ],
                &[
                    ("Kind", "sent"),
                    ("Shard", "2"),
                    ("Run", "\"r  1\""),
                    ("Task", "id"),
                ],
            ],
        ),
        (
            "spacing inside a string",
            FUNCTION,
            [
                BASE,
                &[
                    ("Kind", "sent"),
                    ("Shard", "1"),
                    ("Run", "\"r 1\""),
                    ("Task", "id"),
                    ("TargetCluster", "1"),
                ],
                &[
                    ("Kind", "sent"),
                    ("Shard", "1"),
                    ("Run", "\"r   1\""),
                    ("Task", "id"),
                ],
            ],
        ),
        (
            "a key repeated in every version",
            TABLE,
            [
                &[("\"a\"", "1"), ("\"b\"", "2"), ("\"a\"", "3")],
                &[
                    ("\"a\"", "1"),
                    ("\"b\"", "2"),
                    ("\"a\"", "3"),
                    ("\"longer\"", "4"),
                ],
                &[
                    ("\"a\"", "1"),
                    ("\"much longer\"", "5"),
                    ("\"b\"", "2"),
                    ("\"a\"", "3"),
                ],
            ],
        ),
        (
            "a key repeated on one side",
            TABLE,
            [
                &[("\"a\"", "1"), ("\"b\"", "2")],
                &[("\"a\"", "1"), ("\"b\"", "2"), ("\"longer\"", "4"), ("\"a\"", "3")],
                &[("\"a\"", "1"), ("\"much longer\"", "5"), ("\"b\"", "2")],
            ],
        ),
        (
            "names added at one place",
            FUNCTION,
            [
                BASE,
                &[
                    ("Kind", "sent"),
                    ("Shard", "1"),
                    ("Run", "\"r  1\""),
                    ("Task", "id"),
                    ("TargetCluster", "1"),
                ],
                &[
                    ("Kind", "sent"),
                    ("Shard", "1"),
                    ("Run", "\"r  1\""),
                    ("Task", "id"),
                    ("SourceShard", "2"),
                ],
            ],
        ),
        (
            "calls added at one place",
            TABLE,
            [
                &[("\"a\"", "1"), ("\"b\"", "2")],
                &[("\"a\"", "1"), ("\"b\"", "2"), ("\"longer\"", "next()")],
                &[("\"a\"", "1"), ("\"b\"", "2"), ("\"much longer\"", "next()")],
            ],
        ),
        (
            "receives added at one place",
            TABLE,
            [
                &[("\"a\"", "1"), ("\"b\"", "2")],
                &[("\"a\"", "1"), ("\"b\"", "2"), ("\"longer\"", "<-c")],
                &[("\"a\"", "1"), ("\"b\"", "2"), ("\"much longer\"", "<-c")],
            ],
        ),
        (
            "one call added at two places",
            TABLE,
            [
                &[("\"a\"", "1"), ("\"b\"", "2")],
                &[("\"a\"", "1"), ("\"longer\"", "next()"), ("\"b\"", "2")],
                &[("\"a\"", "1"), ("\"b\"", "2"), ("\"longer\"", "next()")],
            ],
        ),
        (
            "an added name that is a variable",
            "package a\n\nfunc F(sourceShard int) M {\n\treturn M{\n$\t}\n}\n",
            [
                BASE,
                &[
                    ("Kind", "sent"),
                    ("Shard", "1"),
                    ("Run", "\"r  1\""),
                    ("Task", "id"),
                    ("targetCluster", "1"),
                ],
                &[
                    ("Kind", "sent"),
                    ("sourceShard", "2"),
                    ("Shard", "1"),
                    ("Run", "\"r  1\""),
                    ("Task", "id"),
                ],
            ],
        ),
        (
            "names in a map type",
            "package a\n\nfunc F() map[int]int {\n\treturn map[int]int{\n$\t}\n}\n",
            [
                BASE,
                &[
                    ("Kind", "sent"),
                    ("Shard", "1"),
                    ("Run", "\"r  1\""),
                    ("Task", "id"),
                    ("TargetCluster", "1"),
                ],
                &[
                    ("Kind", "sent"),
                    ("SourceShard", "2"),
                    ("Shard", "1"),
                    ("Run", "\"r  1\""),
                    ("Task", "id"),
                ],
            ],
        ),
    ];
    for (name, shell, versions) in cases {
        let [b, o, t] = versions.map(|e| go(shell, e));
        assert_conflict("a.go", name, [&b, &o, &t]);
    }
}

/// A clean pair of additions, to put in shells that must conflict all the same.
const SIDES: [Entries; 3] = [
    BASE,
    &[
        ("Kind", "sent"),
        ("Shard", "1"),
        ("Run", "\"r  1\""),
        ("Task", "id"),
        ("TargetCluster", "1"),
    ],
    &[
        ("Kind", "sent"),
        ("SourceShard", "2"),
        ("Shard", "1"),
        ("Run", "\"r  1\""),
        ("Task", "id"),
    ],
];

#[test]
fn literals_that_cannot_be_read_or_paired_conflict() {
    let [b, o, t] = SIDES.map(|e| go(FUNCTION, e));

    // Above both new keys, so that no other rule merges them apart.
    let note = |s: &str| s.replace("sent,\n", "sent,\n\t\t// Where it is.\n");
    assert_conflict("a.go", "a comment between entries", [&note(&b), &note(&o), &note(&t)]);

    let twice = "package a\n\nfunc Send(id int) {\n\tput(Event{\n$\t})\n\tput(Event{\n$\t})\n}\n";
    let [b, o, t] = SIDES.map(|e| go(twice, e));
    assert_conflict("a.go", "two literals that open alike", [&b, &o, &t]);

    let slice = |items: &str| {
        format!("package a\n\nfunc F() []int {{\n\treturn []int{{\n{items}\t}}\n}}\n")
    };
    assert_conflict(
        "a.go",
        "a slice",
        [
            &slice("\t\t1,\n\t\t2,\n"),
            &slice("\t\t1,\n\t\t2,\n\t\t3,\n"),
            &slice("\t\t1,\n\t\t2,\n\t\t4,\n"),
        ],
    );
}

#[test]
fn a_clash_beside_a_merged_literal_conflicts() {
    let [b, o, t] = SIDES.map(|e| go(METHOD, e));
    let put = |s: &str, call: &str| s.replace("s.put(&e)", call);
    assert_clean(
        "a.go",
        "an edit beside it",
        [&b, &o, &put(&t, "s.send(&e)")],
        &put(
            &go(
                METHOD,
                &[
                    ("Kind", "sent"),
                    ("SourceShard", "2"),
                    ("Shard", "1"),
                    ("Run", "\"r  1\""),
                    ("Task", "id"),
                    ("TargetCluster", "1"),
                ],
            ),
            "s.send(&e)",
        ),
    );
    assert_conflict(
        "a.go",
        "two edits beside it",
        [&b, &put(&o, "s.queue(e)"), &put(&t, "s.send(&e)")],
    );
}

/// `M` and two names both sides add, in a function and in a closure.
const NAMED: [&str; 2] = [
    "func table() M {\n\treturn M{\n$\t}\n}\n",
    "var table = once(func() M {\n\treturn M{\n$\t}\n})\n",
];

/// [`SIDES`] in `shell`, under `above`.
fn named(above: &str, shell: &str) -> [String; 3] {
    SIDES.map(|e| go(&format!("package a\n\n{above}\n{shell}"), e))
}

#[test]
fn names_that_may_be_equal_map_keys_conflict() {
    let values = "var Kind, Shard, Run, Task, SourceShard, TargetCluster = 1, 2, 3, 4, 5, 5\n";
    let cases = [
        ("a map and its keys", format!("type M map[int]int\n\n{values}")),
        ("a map with keys declared elsewhere", "type M map[int]int\n".into()),
        ("a map under two names", "type M N\n\ntype N map[int]int\n".into()),
        ("a type that leads to another file", "type M N\n".into()),
        ("a map in brackets", "type M (map[int]int)\n".into()),
        ("keys of a type declared elsewhere", values.into()),
        ("one key of a type declared elsewhere", "var SourceShard = 5\n".into()),
        ("a base key of a type declared elsewhere", "const Kind = 1\n".into()),
    ];
    for shell in NAMED {
        for (name, above) in &cases {
            let [b, o, t] = named(above, shell);
            assert_conflict("a.go", &format!("{name}: {shell}"), [&b, &o, &t]);
        }
    }
    let shells = [
        ("a map declared in the function", "func table() {\n\ttype M map[int]int\n\tput(M{\n$\t})\n}\n"),
        ("a type parameter", "func table[M ~map[int]int]() M {\n\treturn M{\n$\t}\n}\n"),
        ("another package's map", "func table() b.M {\n\treturn b.M{\n$\t}\n}\n"),
        ("a list by index", "func table() []int {\n\treturn []int{\n$\t}\n}\n"),
    ];
    for (name, shell) in shells {
        // The function's own `M` hides this one.
        let above = format!("type M struct{{ Kind int }}\n\n{values}");
        let [b, o, t] = named(&above, shell);
        assert_conflict("a.go", name, [&b, &o, &t]);
    }
}

#[test]
fn a_map_declared_by_one_side_conflicts() {
    for shell in NAMED {
        let [b, o, _] = named("", shell);
        let [_, _, t] = named("type M map[int]int\n", shell);
        assert_conflict("a.go", shell, [&b, &o, &t]);
    }
}

#[test]
fn fields_of_a_struct_declared_in_the_file_merge() {
    // Variables named like the fields don't matter then.
    let above = "type M struct{ Kind, Shard, Run, Task, SourceShard, TargetCluster any }\n\n\
                 var SourceShard, TargetCluster = 5, 5\n";
    let both: Entries = &[
        ("Kind", "sent"),
        ("SourceShard", "2"),
        ("Shard", "1"),
        ("Run", "\"r  1\""),
        ("Task", "id"),
        ("TargetCluster", "1"),
    ];
    let [function, closure] = NAMED;
    let [b, o, t] = named(above, function);
    let want = go(&format!("package a\n\n{above}\n{function}"), both);
    assert_clean("a.go", function, [&b, &o, &t], &want);
    // `object_keys` takes only a map from a closure (`keyed_entries_in_closure`).
    let [b, o, t] = named(above, closure);
    assert_conflict("a.go", closure, [&b, &o, &t]);
}

/// Code that ends in a bracket right above the registry.
const ABOVE: [&str; 2] = [
    "interface Field {\n  name: string;\n}\n\n",
    "describe('fields', () => {\n  run();\n});\n\n",
];

fn registry(above: &str, entries: &[(&str, &str)]) -> String {
    let entries: String = entries
        .iter()
        .map(|(key, label)| format!("  '{key}': {{\n    name: '{key}',\n    label: t('{label}'),\n  }},\n"))
        .collect();
    format!("{above}export const FIELDS: Record<string, Field> = {{\n{entries}}};\n")
}

#[test]
fn a_registry_below_other_code_merges_by_key() {
    let (a, b) = (("team.a", "A"), ("team.b", "B"));
    let (mine, other) = (("team.mine", "Mine"), ("team.other", "Other"));
    for above in ABOVE {
        for file in ["a.ts", "a.tsx"] {
            let [base, ours, theirs, want, swapped] = [
                &[a, b][..],
                &[a, b, mine],
                &[a, b, other],
                &[a, b, mine, other],
                &[a, b, other, mine],
            ]
            .map(|e| registry(above, e));
            assert_clean_as(file, above, [&base, &ours, &theirs], [&want, &swapped]);
        }
    }
}

#[test]
fn a_doubtful_registry_conflicts() {
    let (a, b) = (("team.a", "A"), ("team.b", "B"));
    let new = |label| ("team.new", label);
    let cases: &[(&str, [Entries; 3])] = &[
        ("one key, two values", [&[a, b], &[a, b, new("X")], &[a, b, new("Y")]]),
        ("removed and edited", [&[a, b], &[a], &[a, ("team.b", "C")]]),
        ("a repeated key", [&[a, b, a], &[a, b, a, new("X")], &[a, b, a, ("team.o", "Y")]]),
        ("spacing in a string", [&[a, b], &[a, ("team.b", "B ")], &[a, ("team.b", " B")]]),
    ];
    for above in ABOVE {
        for (name, versions) in cases {
            let [b, o, t] = versions.map(|e| registry(above, e));
            assert_conflict("a.ts", name, [&b, &o, &t]);
        }
    }
}

#[test]
fn two_variables_with_one_value_as_map_keys_conflict() {
    let above = "package a\n\ntype M map[string]int\n\nvar Kind, Shard, Run, SourceShardLong, TargetClusterVeryLong = \"k\", \"s\", \"r\", \"same\", \"same\"\n\n";
    let base: Entries = &[("Kind", "1"), ("Shard", "2"), ("Run", "3")];
    let ours: Entries = &[
        ("Kind", "1"),
        ("Shard", "2"),
        ("Run", "3"),
        ("TargetClusterVeryLong", "5"),
    ];
    let theirs: Entries = &[
        ("Kind", "1"),
        ("SourceShardLong", "6"),
        ("Shard", "2"),
        ("Run", "3"),
    ];
    for shell in NAMED {
        let [b, o, t] = [base, ours, theirs].map(|e| go(&format!("{above}{shell}"), e));
        assert_conflict("a.go", shell, [&b, &o, &t]);
    }
}

/// `names` as entries, each set to its place in `order`.
fn numbered<'a>(names: &[&'a str], order: &[&str]) -> Vec<(&'a str, &'static str)> {
    const VALUES: [&str; 6] = ["1", "2", "3", "4", "5", "6"];
    let at = |name: &str| order.iter().position(|o| *o == name).expect("a known name");
    names.iter().map(|name| (*name, VALUES[at(name)])).collect()
}

/// Base, ours, theirs and the merge of a literal in `shell`. `names` are three
/// keys of the base, the key ours adds last and the one theirs adds second.
fn apart(shell: &str, names: [&str; 5]) -> [String; 4] {
    let [a, b, c, mine, other] = names;
    [
        &[a, b, c][..],
        &[a, b, c, mine],
        &[a, other, b, c],
        &[a, other, b, c, mine],
    ]
    .map(|keys| go(shell, &numbered(keys, &names)))
}

/// `T{...}` of another package, in a function of a file that declares nothing.
fn qualified(literal: &str) -> String {
    format!("package a\n\nfunc table() any {{\n\treturn {literal}{{\n$\t}}\n}}\n")
}

#[test]
fn unexported_keys_of_another_packages_type_conflict() {
    // Go forbids setting another package's unexported fields: `M` is a map.
    let cases = [
        ("every key", ["kind", "shard", "run", "targetClusterLong", "sourceShard"]),
        ("ours' key", ["Kind", "Shard", "Run", "targetClusterLong", "SourceShard"]),
        ("theirs' key", ["Kind", "Shard", "Run", "TargetClusterLong", "sourceShard"]),
        ("a base key", ["Kind", "shard", "Run", "TargetClusterLong", "SourceShard"]),
        ("a key without case", ["Kind", "Shard", "Run", "_targetClusterLong", "SourceShard"]),
    ];
    for literal in ["b.M", "&b.M", "b.M[int]"] {
        for (name, names) in cases {
            let [b, o, t, _] = apart(&qualified(literal), names);
            assert_conflict("a.go", &format!("{name} of {literal}"), [&b, &o, &t]);
        }
    }
}

#[test]
fn exported_fields_of_another_packages_type_merge() {
    let names = ["Kind", "Shard", "Run", "TargetClusterLong", "SourceShard"];
    for literal in ["b.Event", "&b.Event", "b.Event[int]"] {
        let [b, o, t, want] = apart(&qualified(literal), names);
        assert_clean("a.go", literal, [&b, &o, &t], &want);
    }
    let [.., want] = apart(&qualified("b.Event"), names);
    assert_eq!(
        want,
        "package a\n\nfunc table() any {\n\treturn b.Event{\n\
         \t\tKind:              1,\n\
         \t\tSourceShard:       5,\n\
         \t\tShard:             2,\n\
         \t\tRun:               3,\n\
         \t\tTargetClusterLong: 4,\n\
         \t}\n}\n"
    );
}

#[test]
fn a_receivers_type_parameter_hides_the_struct() {
    let names = ["Kind", "Shard", "Run", "TargetClusterLong", "SourceShard"];
    let shell = |receiver: &str| {
        format!(
            "package a\n\ntype M struct{{ Kind, Shard, Run, SourceShard, TargetClusterLong int }}\n\n\
             func ({receiver}) F() M {{\n\treturn M{{\n$\t}}\n}}\n"
        )
    };
    for receiver in ["s *S[M]", "s S[M]", "*S[M]", "s *S[K, M]"] {
        let [b, o, t, _] = apart(&shell(receiver), names);
        assert_conflict("a.go", receiver, [&b, &o, &t]);
    }
    for receiver in ["s *M", "M", "s *S[K]"] {
        let [b, o, t, want] = apart(&shell(receiver), names);
        assert_clean("a.go", receiver, [&b, &o, &t], &want);
    }
}
