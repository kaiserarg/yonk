//! Both sides insert different objects at one place in a list that is in the
//! argument of a call in a function (bead yonk-cw5k9.73): what keeps both, and
//! what must stay a conflict.
//!
//! The rule is only asked when the line merge conflicts, so every new object
//! has several lines. Each group of conflicts has a control beside it: nearly
//! the same input, which merges.

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

const ECMA: &[&str] = &["a.ts", "a.tsx", "a.js"];
const TS: &[&str] = &["a.ts", "a.tsx"];

/// Merge in both side orders, for each path, with the default diff and with
/// the merge driver's (histogram). `check` also gets whether the sides are
/// swapped.
fn each_way(
    paths: &[&str],
    [base, ours, theirs]: [&str; 3],
    mut check: impl FnMut(&str, bool, MergeOutcome),
) {
    for path in paths {
        for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
            for swapped in [false, true] {
                let (o, t) = if swapped {
                    (theirs, ours)
                } else {
                    (ours, theirs)
                };
                let mut opts = MergeOptions::default();
                opts.line.diff_algorithm = diff;
                let got = merge_files(Path::new(path), base, o, t, &opts);
                let how = format!("{path}, swapped {swapped}, {diff:?}");
                check(&how, swapped, got.expect("merge never errors"));
            }
        }
    }
}

/// `want` is the result as is and with the sides swapped.
fn assert_clean(paths: &[&str], texts: [&str; 3], want: [&str; 2]) {
    each_way(paths, texts, |how, swapped, got| match got {
        MergeOutcome::Clean(text) => assert_eq!(text, want[usize::from(swapped)], "{how}"),
        MergeOutcome::Conflict { merged, .. } => panic!("{how} conflicts:\n{merged}"),
    });
}

fn assert_conflict(paths: &[&str], texts: [&str; 3]) {
    each_way(paths, texts, |how, _, got| {
        if let MergeOutcome::Clean(text) = got {
            panic!("{how} merges clean:\n{text}");
        }
    });
}

/// A list item with these lines, indented by `pad`.
fn item(pad: &str, lines: &[&str]) -> String {
    let body: String = lines.iter().map(|l| format!("{pad}  {l}\n")).collect();
    format!("{pad}{{\n{body}{pad}}},\n")
}

const DEEP: &str = "      ";

/// A tool whose `id` is the code `id`, shown by the component `part`.
fn tool(id: &str, part: &str) -> String {
    let (id, title) = (format!("id: {id},"), format!("title: 'The {part}',"));
    item(DEEP, &[&id, &title, &format!("component: {part},")])
}

/// `Tools.SawV1`, shown by `Saw`.
fn member(part: &str) -> String {
    tool(&format!("Tools.{part}V1"), part)
}

/// `'saw'`, shown by `Saw`.
fn string(part: &str) -> String {
    tool(&format!("'{}'", part.to_lowercase()), part)
}

/// A file that imports `parts`, with `items` in the list of the second call.
fn shed(parts: &[&str], items: &[&str]) -> String {
    let imports: String = parts
        .iter()
        .map(|part| format!("import {{ {part} }} from './parts/{part}';\n"))
        .collect();
    format!(
        "import {{ Tools }} from './tools';\n{imports}\nfunction fillShed({{ links, tools }}: Shed) {{\n  // The links\n  links.register({{ owner: 'core', configs: coreLinks() }});\n\n  // The tools\n  tools.register({{\n    owner: 'core',\n    configs: [\n{}    ],\n  }});\n}}\n",
        items.concat()
    )
}

/// The four components every file of the tests below imports.
const PARTS: [&str; 4] = ["Axe", "Drill", "Saw", "Vise"];

fn all(items: &[&str]) -> String {
    shed(&PARTS, items)
}

type Change = fn(&str) -> String;

fn same(text: &str) -> String {
    text.to_owned()
}

/// Base's `[axe, vise]`, and the files with `ours` and `theirs` between them.
fn between(row: fn(&str) -> String, ours: &[&str], theirs: &[&str]) -> [String; 3] {
    let (axe, vise) = (row("Axe"), row("Vise"));
    [&[][..], ours, theirs].map(|new| all(&[&[axe.as_str()], new, &[vise.as_str()]].concat()))
}

fn conflict_between(ours: &[&str], theirs: &[&str]) {
    let [b, o, t] = between(member, ours, theirs);
    assert_conflict(TS, [&b, &o, &t]);
}

fn clean_between(row: fn(&str) -> String, ours: &[&str], theirs: &[&str]) {
    let [b, o, t] = between(row, ours, theirs);
    let [_, both, swapped] = between(row, &[ours, theirs].concat(), &[theirs, ours].concat());
    assert_clean(TS, [&b, &o, &t], [&both, &swapped]);
}

/// Whether the usual two tools merge when `change` is made to all versions.
fn changed(paths: &[&str], row: fn(&str) -> String, change: Change, clean: bool) {
    let (saw, drill) = (&row("Saw"), &row("Drill"));
    let [b, o, t] = between(row, &[saw], &[drill]).map(|file| change(&file));
    if clean {
        let want = between(row, &[saw, drill], &[drill, saw]).map(|file| change(&file));
        assert_clean(paths, [&b, &o, &t], [&want[1], &want[2]]);
    } else {
        assert_conflict(paths, [&b, &o, &t]);
    }
}

/// Plain JavaScript: no type on the parameter.
fn untyped(file: &str) -> String {
    file.replace(": Shed", "")
}

#[test]
fn new_objects_with_an_import_each_are_both_kept() {
    let (axe, vise) = (&member("Axe"), &member("Vise"));
    let (saw, drill) = (&member("Saw"), &member("Drill"));
    // The imports are apart, as in the real file: their merge isn't at issue.
    let file = |parts: &[&str], new: &[&str]| {
        shed(parts, &[&[axe.as_str()], new, &[vise.as_str()]].concat())
    };
    let base = ["Axe", "Hook", "Vise"];
    let both = ["Drill", "Axe", "Hook", "Saw", "Vise"];
    assert_clean(
        TS,
        [
            &file(&base, &[]),
            &file(&["Axe", "Hook", "Saw", "Vise"], &[saw]),
            &file(&["Drill", "Axe", "Hook", "Vise"], &[drill]),
        ],
        [&file(&both, &[saw, drill]), &file(&both, &[drill, saw])],
    );
}

#[test]
fn string_ids_and_member_ids_are_kept() {
    for row in [member, string] {
        changed(TS, row, same, true);
        changed(ECMA, row, untyped, true);
        clean_between(row, &[&row("Saw"), &row("Hook")], &[&row("Drill")]);
    }
}

#[test]
fn objects_at_the_start_and_the_end_are_kept() {
    let (axe, saw, drill) = (&member("Axe"), &member("Saw"), &member("Drill"));
    assert_clean(
        TS,
        [&all(&[axe]), &all(&[saw, axe]), &all(&[drill, axe])],
        [&all(&[saw, drill, axe]), &all(&[drill, saw, axe])],
    );
    assert_clean(
        TS,
        [&all(&[axe]), &all(&[axe, saw]), &all(&[axe, drill])],
        [&all(&[axe, saw, drill]), &all(&[axe, drill, saw])],
    );
}

#[test]
fn other_functions_and_calls_are_read_too() {
    let changes: [Change; 7] = [
        |f| f.replace("\n", "\r\n"),
        |f| f.replace("function fillShed", "export async function fillShed"),
        |f| f.replace("function fillShed", "export default function fillShed"),
        |f| {
            f.replace("function", "async function")
                .replace("tools.register(", "await tools.register(")
        },
        |f| f.replace("tools.register(", "this.shed.tools.register("),
        // The list itself is the argument.
        |f| {
            f.replace(
                "tools.register({\n    owner: 'core',\n    configs: [",
                "add([",
            )
            .replace("    ],\n  });", "  ]);")
        },
        |f| f.replace("    ],\n  });", "    ] satisfies Tool[],\n  } as Config);"),
    ];
    for change in changes {
        changed(TS, member, change, true);
    }
}

#[test]
fn the_same_id_conflicts() {
    let saw = &member("Saw");
    clean_between(member, &[saw], &[&member("Drill")]);
    // With other content on each side.
    conflict_between(&[saw], &[&tool("Tools.SawV1", "Drill")]);
    let [b, o, t] = between(string, &[&string("Saw")], &[&tool("\"saw\"", "Drill")]);
    assert_conflict(TS, [&b, &o, &t]);
    // One that the list has already.
    conflict_between(&[saw], &[&tool("Tools.AxeV1", "Drill")]);
}

#[test]
fn ids_that_may_be_the_same_conflict() {
    // `Tools.DrillV1` may be `'saw'`, and `Parts.SawV1` may be `Tools.DrillV1`.
    for id in ["'saw'", "Parts.SawV1"] {
        conflict_between(&[&tool(id, "Saw")], &[&member("Drill")]);
    }
}

#[test]
fn the_same_component_or_title_conflicts() {
    let saw = member("Saw");
    conflict_between(&[&saw], &[&member("Drill").replace(": Drill", ": Saw")]);
    conflict_between(&[&saw], &[&member("Drill").replace("The Drill", "The Saw")]);
}

#[test]
fn an_id_that_is_a_call_or_a_variable_conflicts() {
    for id in [
        "makeId('saw')",
        "Tools.make()",
        "sawId",
        "SAW_ID",
        "props.id",
        "Tools.Saw.V1",
        "Tools['SawV1']",
        "Tools?.SawV1",
        "`saw`",
        "''",
    ] {
        conflict_between(&[&tool(id, "Saw")], &[&member("Drill")]);
        // On an object that was there before.
        let (old, axe) = (&tool(id, "Hook"), &member("Axe"));
        let (saw, drill) = (&member("Saw"), &member("Drill"));
        assert_conflict(
            TS,
            [
                &all(&[old, axe]),
                &all(&[old, axe, saw]),
                &all(&[old, axe, drill]),
            ],
        );
    }
}

#[test]
fn an_object_without_an_id_conflicts() {
    let nameless = item(DEEP, &["title: 'The Saw',", "component: Saw,"]);
    conflict_between(&[&nameless], &[&member("Drill")]);
    // Another key doesn't stand in for it, as it does in a constant.
    fn named(part: &str) -> String {
        string(part).replace("id:", "name:")
    }
    changed(TS, named, same, false);
}

/// `extra` is in the list in all three versions, before the usual objects.
fn beside(extra: &str, clean: bool) {
    let (axe, saw, drill) = (&member("Axe"), &member("Saw"), &member("Drill"));
    let file = |new: &[&str]| all(&[&[extra, axe.as_str()], new].concat());
    let (b, o, t) = (file(&[]), file(&[saw]), file(&[drill]));
    if clean {
        let want = [&file(&[saw, drill]), &file(&[drill, saw])];
        assert_clean(TS, [&b, &o, &t], want.map(String::as_str));
    } else {
        assert_conflict(TS, [&b, &o, &t]);
    }
}

#[test]
fn a_spread_conflicts() {
    beside(&member("Hook"), true);
    beside("      ...moreTools,\n", false);
    beside(
        &member("Hook").replace("title:", "...defaults,\n        title:"),
        false,
    );
    let drill = &member("Drill");
    conflict_between(&[&member("Saw"), "      ...moreTools,\n"], &[drill]);
    let spread = member("Saw").replace("title:", "...defaults,\n        title:");
    conflict_between(&[&spread], &[drill]);
}

#[test]
fn a_condition_conflicts() {
    let hook = member("Hook");
    let object = hook.trim().trim_end_matches(',');
    for entry in [
        format!("{DEEP}hasHook && {object},\n"),
        format!(
            "{DEEP}hasHook ? {object} : {},\n",
            object.replace("Hook", "Nail")
        ),
    ] {
        beside(&entry, false);
        let new = entry.replace("Hook", "Saw");
        conflict_between(&[&member("Hook"), &new], &[&member("Drill")]);
    }
    // Around the list.
    changed(
        TS,
        member,
        |f| {
            f.replace("configs: [", "configs: full ? [")
                .replace("    ],\n", "    ] : [],\n")
        },
        false,
    );
    changed(
        TS,
        member,
        |f| f.replace("configs: [", "configs: full && ["),
        false,
    );
}

#[test]
fn an_object_with_a_key_for_its_place_conflicts() {
    let with =
        |part: &str, line: &str| member(part).replace("title:", &format!("{line}\n        title:"));
    clean_between(
        member,
        &[&with("Saw", "size: 1,")],
        &[&with("Drill", "size: 2,")],
    );
    beside(&with("Hook", "size: 1,"), true);
    for key in [
        "order",
        "position",
        "sortOrder",
        "'tab-index'",
        "zIndex",
        "priority",
        "rank",
        "weight",
    ] {
        let line = |n: u32| format!("{key}: {n},");
        // Also when the two differ, on one side only, or only in base.
        let (saw, drill) = (with("Saw", &line(1)), with("Drill", &line(2)));
        conflict_between(&[&saw], &[&drill]);
        conflict_between(&[&saw], &[&member("Drill")]);
        beside(&with("Hook", &line(1)), false);
    }
    // In an object of the object.
    let nested = with("Saw", "layout: { order: 1 },");
    conflict_between(&[&nested], &[&member("Drill")]);
}

#[test]
fn a_call_whose_result_is_used_or_that_has_more_arguments_conflicts() {
    let changes: [Change; 9] = [
        |f| f.replace("tools.register(", "const [a, b] = tools.register("),
        |f| f.replace("tools.register(", "last = tools.register("),
        |f| f.replace("tools.register(", "return tools.register("),
        |f| f.replace("    ],\n  });", "    ],\n  }).start();"),
        |f| f.replace("tools.register(", "start(tools).register("),
        |f| f.replace("tools.register(", "new Tools("),
        |f| f.replace("tools.register(", "tools.register(2, "),
        |f| f.replace("    ],\n  });", "    ],\n  }, 2);"),
        |f| f.replace("tools.register(", "if (tools) tools.register("),
    ];
    for change in changes {
        changed(TS, member, change, false);
    }
}

#[test]
fn a_method_or_an_arrow_function_conflicts() {
    let changes: [Change; 2] = [
        |f| {
            f.replace("function fillShed(", "const fillShed = (")
                .replace("Shed) {", "Shed) => {")
        },
        |f| f.replace("function fillShed(", "class Filler {\n  fillShed(") + "}\n",
    ];
    for change in changes {
        changed(TS, member, change, false);
    }
}

#[test]
fn a_second_edit_in_the_function_conflicts() {
    let [b, o, t] = between(member, &[&member("Saw")], &[&member("Drill")]);
    for (from, to) in [
        // In the call, in another statement, a new statement, the parameters.
        ("owner: 'core',\n", "owner: 'shed',\n"),
        ("coreLinks()", "allLinks()"),
        ("  // The tools\n", "  links.clear();\n\n  // The tools\n"),
        ("{ links, tools }", "{ tools, links }"),
        ("tools.register(", "tools.replace("),
        // A neighbour of the new object.
        ("The Vise", "The best Vise"),
    ] {
        assert!(o.contains(from), "{from}");
        assert_conflict(TS, [&b, &o.replace(from, to), &t]);
    }
}

#[test]
fn a_removed_neighbour_conflicts() {
    let [axe, saw, drill, vise] = &["Axe", "Saw", "Drill", "Vise"].map(member);
    // Of another shape, so that the diff doesn't read its removal and the new
    // object as renames.
    let hook = &item(
        DEEP,
        &["id: Tools.HookV1,", "sizes: ['s', 'l'],", "steel: true,"],
    );
    let (base, theirs) = (all(&[hook, axe, vise]), all(&[hook, axe, drill, vise]));
    let ours = all(&[hook, axe, saw, vise]);
    let both = [&[saw, drill], &[drill, saw]].map(|[x, y]| all(&[hook, axe, x, y, vise]));
    assert_clean(TS, [&base, &ours, &theirs], [&both[0], &both[1]]);
    for ours in [all(&[hook, axe, saw]), all(&[axe, saw, vise])] {
        assert_conflict(TS, [&base, &ours, &theirs]);
    }
}

#[test]
fn a_new_object_that_uses_what_the_other_side_deleted_conflicts() {
    let [b, o, t] = between(member, &[&member("Saw")], &[&member("Drill")]);
    let import = "import { Saw } from './parts/Saw';\n";
    // Imported, or defined in the file.
    for definition in [import, "const Saw = lazy(() => load('saw'));\n"] {
        let [b, o, t] = [&b, &o, &t].map(|file| file.replace(import, definition));
        assert!(t.contains(definition));
        assert_conflict(TS, [&b, &o, &t.replace(definition, "")]);
    }
    // In a field that is more than the name.
    let sized = member("Saw").replace("title:", "size: 2 * SAW_SIZE,\n        title:");
    conflict_between(&[&sized], &[&member("Drill")]);
}

#[test]
fn a_new_object_whose_id_the_other_side_deleted_conflicts() {
    let import = "import { Tools } from './tools';\n";
    let line = "  SawV1: 'saw',\n";
    let constant = format!(
        "const Tools = {{\n  AxeV1: 'axe',\n{line}  HookV1: 'hook',\n  DrillV1: 'drill',\n  ViseV1: 'vise',\n}};\n"
    );
    let as_enum = |text: &str| {
        text.replace("const Tools =", "enum Tools")
            .replace("V1: ", "V1 = ")
            .replace("};", "}")
    };
    let (saw, drill) = (&member("Saw"), &member("Drill"));
    let files = between(member, &[saw], &[drill]);
    let want = between(member, &[saw, drill], &[drill, saw]);
    for (tools, line) in [
        (as_enum(&constant), as_enum(line)),
        (constant.clone(), line.to_owned()),
    ] {
        let [b, o, t] = files.each_ref().map(|f| f.replace(import, &tools));
        let [_, both, swapped] = want.each_ref().map(|f| f.replace(import, &tools));
        assert_clean(TS, [&b, &o, &t], [&both, &swapped]);
        assert!(t.contains(&line));
        // Deleted, renamed, or with the value of another one.
        for now in [
            String::new(),
            line.replace("SawV1", "SawV2"),
            line.replace("'saw'", "'drill'"),
        ] {
            assert_conflict(TS, [&b, &o, &t.replace(&line, &now)]);
        }
    }
}

/// `const Tools = {..}` with these lines, and the same as an `enum`.
fn definitions(lines: &[&str]) -> [String; 2] {
    let body = |sep: &str| -> String {
        let lines = lines.iter().map(|l| format!("  {},\n", l.replace(':', sep)));
        lines.collect()
    };
    [
        format!("const Tools = {{\n{}}} as const;\n", body(":")),
        format!("enum Tools {{\n{}}}\n", body(" =")),
    ]
}

/// The usual two tools, with `Tools` defined in the file by these lines in
/// base, ours and theirs. The definition is base's when they merge clean.
fn defined(lines: [&[&str]; 3], clean: bool) {
    let import = "import { Tools } from './tools';\n";
    let (saw, drill) = (&member("Saw"), &member("Drill"));
    let files = between(member, &[saw], &[drill]);
    let want = between(member, &[saw, drill], &[drill, saw]);
    let [b, o, t] = lines.map(definitions);
    for i in 0..2 {
        let with = |file: &str, tools: &[String; 2]| file.replace(import, &tools[i]);
        let texts = [&with(&files[0], &b), &with(&files[1], &o), &with(&files[2], &t)];
        if clean {
            assert_clean(
                TS,
                texts.map(String::as_str),
                [&with(&want[1], &b), &with(&want[2], &b)],
            );
        } else {
            assert_conflict(TS, texts.map(String::as_str));
        }
    }
}

const AXE: &str = "AxeV1: 'axe'";
const HOOK: &str = "HookV1: 'hook'";
const VISE: &str = "ViseV1: 'vise'";
const SAW: &str = "SawV1: 'saw'";
const DRILL: &str = "DrillV1: 'drill'";

#[test]
fn members_that_both_sides_add_with_the_same_value_conflict() {
    let base: &[&str] = &[AXE, HOOK, VISE];
    let same = "DrillV1: 'saw'";
    // At the same place, and apart.
    defined([base, &[AXE, SAW, HOOK, VISE], &[AXE, same, HOOK, VISE]], false);
    defined([base, &[SAW, AXE, HOOK, VISE], &[AXE, HOOK, VISE, same]], false);
    defined([base, &[AXE, HOOK, VISE, SAW], &[same, AXE, HOOK, VISE]], false);
}

#[test]
fn a_constant_that_already_has_a_value_twice_conflicts() {
    let all: &[&str] = &[AXE, SAW, DRILL, VISE];
    defined([all; 3], true);
    defined([&[AXE, SAW, "DrillV1: 'saw'", VISE]; 3], false);
    // As that of an object in base.
    defined([&[AXE, SAW, "DrillV1: 'axe'", VISE]; 3], false);
    // A value that can't be read.
    defined([&[AXE, SAW, "DrillV1: drillId", VISE]; 3], false);
}

#[test]
fn a_value_on_the_line_after_its_key_that_the_other_side_changed_conflicts() {
    let (saw, now) = ("SawV1:\n    'saw'", "SawV1:\n    'drill'");
    let base: &[&str] = &[AXE, saw, HOOK, DRILL, VISE];
    let changed: &[&str] = &[AXE, now, HOOK, DRILL, VISE];
    defined([base; 3], true);
    // By the side that doesn't add the object, by the one that does, by both.
    defined([base, base, changed], false);
    defined([base, changed, base], false);
    defined([base, changed, changed], false);
}

#[test]
fn a_constant_that_a_side_writes_to_or_imports_from_elsewhere_conflicts() {
    let [b, o, t] = between(member, &[&member("Saw")], &[&member("Drill")]);
    let import = "import { Tools } from './tools';\n";
    for now in [
        "import { Tools } from './newTools';\n",
        "import { NewTools as Tools } from './tools';\n",
        "import { Tools } from './tools';\nTools.HookV1 = 'hook';\n",
        "import { Tools } from './tools';\nObject.assign(Tools, more);\n",
    ] {
        assert_conflict(TS, [&b, &o.replace(import, now), &t]);
        assert_conflict(TS, [&b, &o, &t.replace(import, now)]);
    }
    // Another way to define it, the same in all versions.
    for tools in [
        "const Tools = makeTools();\n",
        "class Tools {\n  static SawV1 = 'saw';\n}\n",
        "const { Tools } = lib;\nconst Tools = lib.Tools;\n",
    ] {
        let [b, o, t] = [&b, &o, &t].map(|file| file.replace(import, tools));
        assert_conflict(TS, [&b, &o, &t]);
    }
}

#[test]
fn a_cut_off_file_never_panics() {
    let [b, o, t] = between(member, &[&member("Saw")], &[&member("Drill")]);
    let opts = MergeOptions::default();
    for end in (0..o.len()).filter(|&i| o.is_char_boundary(i)) {
        let got = merge_files(Path::new("a.ts"), &b, &o[..end], &t, &opts);
        got.expect("merge never errors");
    }
}
