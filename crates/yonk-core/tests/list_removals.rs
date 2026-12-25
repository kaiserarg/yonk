//! A JSX child one side put under a condition, next to a child the other side
//! added, and removals from lists that stay a conflict (bead yonk-cw5k9.10).

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

const JSX: &[&str] = &["a.tsx", "a.jsx"];
const TS: &[&str] = &["a.ts", "a.tsx"];

fn merge(path: &str, texts: [&str; 3], diff: DiffAlgorithm) -> MergeOutcome {
    let [base, ours, theirs] = texts;
    let mut opts = MergeOptions::default();
    opts.line.diff_algorithm = diff;
    merge_files(Path::new(path), base, ours, theirs, &opts).expect("merge never errors")
}

/// Merge in both side orders, for each path, with the default diff and with
/// the merge driver's (histogram).
fn each_way(
    paths: &[&str],
    [base, ours, theirs]: [&str; 3],
    mut check: impl FnMut(&str, MergeOutcome),
) {
    for path in paths {
        for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
            for (order, texts) in [
                ("as is", [base, ours, theirs]),
                ("swapped", [base, theirs, ours]),
            ] {
                check(&format!("{path}, {order}, {diff:?}"), merge(path, texts, diff));
            }
        }
    }
}

fn assert_clean(paths: &[&str], texts: [&str; 3], want: &str) {
    each_way(paths, texts, |how, got| match got {
        MergeOutcome::Clean(text) => assert_eq!(text, want, "{how}"),
        MergeOutcome::Conflict { merged, .. } => panic!("{how} conflicts:\n{merged}"),
    });
}

fn assert_conflict(paths: &[&str], texts: [&str; 3]) {
    each_way(paths, texts, |how, got| {
        if let MergeOutcome::Clean(text) = got {
            panic!("{how} merges clean:\n{text}");
        }
    });
}

/// A component whose toolbar holds `children` between two others.
fn bar(children: &str) -> String {
    format!(
        "export function Bar({{id, compact, edit}}) {{\n  return (\n    <Row gap=\"sm\">\n      <Star id={{id}} />\n{children}      <Close />\n    </Row>\n  );\n}}\n"
    )
}

const CHILD: &str = "      {edit(id)}\n";
const GUARDED: &str = "      {!compact && edit(id)}\n";
const EXPORT: &str = "      <section id={id}>\n        <Icon />\n      </section>\n";
const HISTORY: &str = "      {id && (\n        <History />\n      )}\n";

fn conflict_between(ours: &[&str], theirs: &[&str]) {
    let [b, o, t] = [bar(CHILD), bar(&ours.concat()), bar(&theirs.concat())];
    assert_conflict(JSX, [&b, &o, &t]);
}

#[test]
fn a_child_added_below_a_rewritten_one_stays_below() {
    let [b, o, t, want] = [
        bar(CHILD),
        bar(&[EXPORT, GUARDED].concat()),
        bar(&[CHILD, HISTORY].concat()),
        bar(&[EXPORT, GUARDED, HISTORY].concat()),
    ];
    assert_clean(JSX, [&b, &o, &t], &want);
}

#[test]
fn a_child_added_above_a_rewritten_one_stays_above() {
    let [b, o, t, want] = [
        bar(CHILD),
        bar(&[GUARDED, EXPORT].concat()),
        bar(&[HISTORY, CHILD].concat()),
        bar(&[HISTORY, GUARDED, EXPORT].concat()),
    ];
    assert_clean(JSX, [&b, &o, &t], &want);
}

/// The function's unit can start with the end of the type above it.
#[test]
fn a_type_above_the_component_does_not_matter() {
    let file = |children: &str| {
        let bar = bar(children).replace("edit})", "edit}: Props)");
        format!("import {{Row}} from './row';\n\ntype Props = {{\n  id: string;\n  compact: boolean;\n  edit: (id: string) => void;\n}};\n\n{bar}")
    };
    let [b, o, t, want] = [
        file(CHILD),
        file(&[EXPORT, GUARDED].concat()),
        file(&[CHILD, HISTORY].concat()),
        file(&[EXPORT, GUARDED, HISTORY].concat()),
    ];
    assert_clean(&["a.tsx"], [&b, &o, &t], &want);
}

#[test]
fn a_changed_expression_conflicts() {
    conflict_between(&[EXPORT, "      {!compact && edit(id, 1)}\n"], &[CHILD, HISTORY]);
}

#[test]
fn a_removed_expression_conflicts() {
    conflict_between(&[EXPORT], &[CHILD, HISTORY]);
}

#[test]
fn another_operator_conflicts() {
    conflict_between(&[EXPORT, "      {compact || edit(id)}\n"], &[CHILD, HISTORY]);
}

#[test]
fn a_child_between_the_rewritten_one_and_the_new_one_conflicts() {
    conflict_between(&[GUARDED, EXPORT], &[CHILD, HISTORY]);
}

#[test]
fn children_added_on_both_sides_of_the_rewritten_one_conflict() {
    conflict_between(&[EXPORT, GUARDED], &["      <Undo />\n", CHILD, HISTORY]);
}

#[test]
fn an_element_both_sides_add_conflicts() {
    let same = "      <p>\n        <section id={id} />\n      </p>\n";
    conflict_between(&[EXPORT, GUARDED], &[CHILD, same]);
}

#[test]
fn a_new_child_that_uses_the_expression_conflicts() {
    conflict_between(&[EXPORT, GUARDED], &[CHILD, "      <p>{edit(id)}</p>\n"]);
}

#[test]
fn a_comment_or_text_in_the_changed_lines_conflicts() {
    conflict_between(&["      {/* why */}\n", GUARDED], &[CHILD, HISTORY]);
    conflict_between(&[EXPORT, GUARDED], &[CHILD, "      {/* why */}\n", HISTORY]);
    conflict_between(&[EXPORT, GUARDED], &[CHILD, "      some text\n"]);
}

#[test]
fn a_neighbour_that_changed_too_conflicts() {
    let [b, o, t] = [
        bar(CHILD),
        bar(&[EXPORT, GUARDED].concat()).replace("<Close />", "<Close now />"),
        bar(&[CHILD, HISTORY].concat()),
    ];
    assert_conflict(JSX, [&b, &o, &t]);
}

#[test]
fn a_parent_whose_tag_changed_too_conflicts() {
    let [b, o, t] = [
        bar(CHILD),
        bar(&[EXPORT, GUARDED].concat()).replace("gap=\"sm\"", "gap=\"lg\""),
        bar(&[CHILD, HISTORY].concat()),
    ];
    assert_conflict(JSX, [&b, &o, &t]);
}

#[test]
fn an_expression_that_is_also_put_elsewhere_conflicts() {
    let [b, o, t] = [
        bar(CHILD),
        bar(&[EXPORT, GUARDED].concat()).replace("  return (", "  const old = edit(id);\n  return ("),
        bar(&[CHILD, HISTORY].concat()),
    ];
    assert_conflict(JSX, [&b, &o, &t]);
}

/// `Bar` with the guard's name declared in the body, as `head` says.
fn with_head(head: &str, children: &str) -> String {
    bar(children)
        .replace("id, compact, edit", "id, edit")
        .replace("  return (", &format!("{head}  return ("))
}

const COMPACT: &str = "  const compact = useCompact();\n";

#[test]
fn a_guard_on_a_constant_the_other_side_keeps_merges() {
    let [b, o, t, want] = [
        with_head(COMPACT, CHILD),
        with_head(COMPACT, GUARDED),
        with_head(COMPACT, &[CHILD, HISTORY].concat()),
        with_head(COMPACT, &[GUARDED, HISTORY].concat()),
    ];
    assert_clean(JSX, [&b, &o, &t], &want);
}

/// The side with the condition can declare its name itself.
#[test]
fn a_guard_on_a_constant_declared_with_it_merges() {
    let [b, o, t, want] = [
        with_head("", CHILD),
        with_head(COMPACT, GUARDED),
        with_head("", &[CHILD, HISTORY].concat()),
        with_head(COMPACT, &[GUARDED, HISTORY].concat()),
    ];
    assert_clean(JSX, [&b, &o, &t], &want);
}

#[test]
fn a_guard_on_a_constant_the_other_side_removes_renames_or_moves_conflicts() {
    let [b, o] = [CHILD, GUARDED].map(|c| with_head(COMPACT, c));
    for head in [
        "",
        "  const small = useCompact();\n",
        "  const {compact: small} = useCompact();\n",
        "  if (id) {\n    const compact = useCompact();\n    log(compact);\n  }\n",
    ] {
        let t = with_head(head, &[CHILD, HISTORY].concat());
        assert_conflict(JSX, [&b, &o, &t]);
    }
}

#[test]
fn a_guard_on_a_var_the_other_side_removes_conflicts() {
    let head = "  if (id) {\n    var compact = useCompact();\n  }\n";
    let [b, o] = [CHILD, GUARDED].map(|c| with_head(head, c));
    let t = with_head("", &[CHILD, HISTORY].concat());
    assert_conflict(JSX, [&b, &o, &t]);
}

#[test]
fn a_guard_on_a_parameter_the_other_side_removes_or_renames_conflicts() {
    let [b, o] = [bar(CHILD), bar(GUARDED)];
    for names in ["id, edit", "id, small, edit", "id, compact: small, edit"] {
        let t = bar(&[CHILD, HISTORY].concat()).replace("id, compact, edit", names);
        assert_conflict(JSX, [&b, &o, &t]);
    }
}

/// The name still exists, but the other side made it mean something else.
#[test]
fn a_guard_on_a_name_the_other_side_declares_anew_conflicts() {
    let file = |head: &str, children: &str| {
        format!("const compact = true;\n\n{}", with_head(head, children))
    };
    let [b, o, t] = [
        file("", CHILD),
        file("", GUARDED),
        file(COMPACT, &[CHILD, HISTORY].concat()),
    ];
    assert_conflict(JSX, [&b, &o, &t]);
}

#[test]
fn a_guard_on_a_name_from_the_file_that_the_other_side_removes_conflicts() {
    for top in [
        "const compact = isCompact();\n\n",
        "import {compact} from './compact';\n\n",
    ] {
        let [b, o] = [CHILD, GUARDED].map(|c| format!("{top}{}", with_head("", c)));
        let t = with_head("", &[CHILD, HISTORY].concat());
        assert_conflict(JSX, [&b, &o, &t]);
    }
}

#[test]
fn a_guard_on_a_property_the_other_side_removes_conflicts() {
    let file = |ty: &str, children: &str| {
        bar(children).replace("{id, compact, edit}", &format!("{{id, props}}: {{{ty}}}"))
    };
    let [b, o, t] = [
        file("id: string; props: {compact: boolean}", CHILD),
        file(
            "id: string; props: {compact: boolean}",
            "      {!props.compact && edit(id)}\n",
        ),
        file("id: string; props: {}", &[CHILD, HISTORY].concat()),
    ];
    assert_conflict(&["a.tsx"], [&b, &o, &t]);
}

/// The same with the sides swapped: the new child uses what the side with the
/// condition removed.
#[test]
fn a_new_child_that_uses_a_name_the_other_side_removes_conflicts() {
    let head = "  const {user, compact} = useView();\n";
    let new = "      <p title={user} />\n";
    let [b, t] = [CHILD.to_owned(), [CHILD, new].concat()].map(|c| with_head(head, &c));
    for head in [
        "  const {compact} = useView();\n",
        "  const {user: owner, compact} = useView();\n",
    ] {
        assert_conflict(JSX, [&b, &with_head(head, GUARDED), &t]);
    }
}

#[test]
fn a_thing_both_sides_add_conflicts_when_one_is_under_a_condition() {
    for (ours, theirs) in [
        ("{exportbutton(id)}", "{id && exportbutton(id)}"),
        ("{exportbutton(id)}", "{id ? exportbutton(id, 1) : null}"),
        ("<button>Export</button>", "{id && <button>Export</button>}"),
        ("<button>Export</button>", "{id && (<button>\n        Export\n      </button>)}"),
        ("<button>Export</button>", "{id && <button big>Export</button>}"),
        ("<Export />", "{id && <Export />}"),
        ("<Export />", "{id && <Export></Export>}"),
        ("{label}", "{id && label}"),
    ] {
        for (a, b) in [(ours, theirs), (theirs, ours)] {
            let [a, b] = [a, b].map(|c| format!("      {c}\n"));
            conflict_between(&[&a, GUARDED], &[CHILD, &b]);
            conflict_between(&[GUARDED, &a], &[&b, CHILD]);
        }
    }
}

/// One side adds it next to the child, the other in another place.
#[test]
fn a_thing_both_sides_add_in_different_places_conflicts() {
    let [b, o, t] = [
        bar(CHILD),
        bar(GUARDED).replace("      <Star", "      <button>Export</button>\n      <Star"),
        bar(&[CHILD, "      {id && <button>Export</button>}\n"].concat()),
    ];
    assert_conflict(JSX, [&b, &o, &t]);
}

/// Three constants, so that lines added after the first and after the third
/// don't touch.
const HEAD: [&str; 3] = [
    "  const one = first(id);\n",
    "  const two = second(id);\n",
    "  const six = third(id);\n",
];

#[test]
fn a_name_both_sides_declare_conflicts() {
    let [one, two, six] = HEAD;
    let head = HEAD.concat();
    let ours = [one, "  const extra = f();\n", two, six].concat();
    for extra in [
        "  const extra = g();\n",
        "  const {extra} = g();\n",
        "  function extra() {}\n",
        "  if (six) {\n    var extra = g();\n  }\n",
    ] {
        let theirs = [&*head, extra].concat();
        let [b, o, t] = [
            with_head(&head, CHILD),
            with_head(&ours, "      {one && edit(id)}\n"),
            with_head(&theirs, &[CHILD, HISTORY].concat()),
        ];
        assert_conflict(JSX, [&b, &o, &t]);
    }
}

#[test]
fn a_name_one_side_adds_as_a_parameter_and_the_other_in_the_body_conflicts() {
    let new = [CHILD, "      <History />\n"].concat();
    let body = [COMPACT, "  const extra = f();\n"].concat();
    let param = |file: String| file.replace("id, edit", "id, extra, edit");
    let b = with_head(COMPACT, CHILD);
    for [o, t] in [
        [with_head(&body, GUARDED), param(with_head(COMPACT, &new))],
        [param(with_head(COMPACT, GUARDED)), with_head(&body, &new)],
    ] {
        assert_conflict(JSX, [&b, &o, &t]);
    }
}

/// `Bar` with a type for its props on lines of its own.
fn with_props(types: &[&str], children: &str) -> String {
    let types: String = types.iter().map(|t| format!("  {t};\n")).collect();
    bar(children).replace(
        "{id, compact, edit}",
        &format!("{{id, edit, ...props}}: {{\n{types}}}"),
    )
}

/// The other side adds an attribute of the same name, so the name stands in
/// the unit as often as before.
#[test]
fn a_removed_property_conflicts_when_an_attribute_has_its_name() {
    let id = "id: string";
    for (compact, guard) in [
        ("compact: boolean", "      {!props.compact && edit(id)}\n"),
        ("'compact': boolean", "      {!props.compact && edit(id)}\n"),
        ("compact: boolean", "      {!props['compact'] && edit(id)}\n"),
        ("compact: boolean", "      {!props[`compact`] && edit(id)}\n"),
    ] {
        let all = [id, compact, "last: string"];
        let [b, o, t] = [
            with_props(&all, CHILD),
            with_props(&all, guard),
            with_props(
                &[id, "last: string"],
                &[CHILD, "      <p compact />\n"].concat(),
            ),
        ];
        assert_conflict(&["a.tsx"], [&b, &o, &t]);
    }
}

/// The mirror: the side with the condition removes what the new child uses.
#[test]
fn a_new_child_that_uses_a_removed_property_conflicts() {
    let all = ["id: string", "user: string", "compact: boolean"];
    let guard = "      {!props.compact && edit(id)}\n";
    let [b, o, t] = [
        with_props(&all, CHILD),
        with_props(
            &["id: string", "compact: boolean"],
            &["      <p user=\"x\" />\n", guard].concat(),
        ),
        with_props(&all, &[CHILD, "      <p title={props.user} />\n"].concat()),
    ];
    assert_conflict(&["a.tsx"], [&b, &o, &t]);
}

#[test]
fn elements_with_the_same_tag_or_key_on_both_sides_conflict() {
    for (ours, theirs) in [
        (
            "<button kind=\"a\">Save</button>",
            "<button kind=\"b\">Send</button>",
        ),
        ("<Menu.Item a />", "<Menu.Item b />"),
        ("<Save key=\"extra\" />", "<Send key={'extra'} />"),
        ("<Save key={`extra`} />", "<Send now key=\"extra\" />"),
    ] {
        let under = |c: &str| format!("{{id && {c}}}");
        for [a, b] in [
            [ours.to_owned(), theirs.to_owned()],
            [ours.to_owned(), under(theirs)],
            [under(ours), theirs.to_owned()],
            [under(ours), under(theirs)],
        ] {
            let [a, b] = [a, b].map(|c| format!("      {c}\n"));
            conflict_between(&[&a, GUARDED], &[CHILD, &b]);
            conflict_between(&[GUARDED, &a], &[&b, CHILD]);
        }
    }
}

/// Only added elements count: one side moves a `Feature`, the other adds one.
#[test]
fn an_element_one_side_moves_and_a_new_one_with_its_tag_merge() {
    let import = "      <Feature name=\"import\" />\n";
    let long = "      <Menu>\n        <Undo />\n        <Redo />\n      </Menu>\n";
    let new = "      <Feature name=\"history\" />\n";
    let [b, o, t, want] = [
        bar(&[import, long, CHILD].concat()),
        bar(&[long, import, GUARDED].concat()),
        bar(&[import, long, CHILD, new].concat()),
        bar(&[long, import, GUARDED, new].concat()),
    ];
    assert_clean(JSX, [&b, &o, &t], &want);
}

/// `Bar` below `top`, which can declare what its children use.
fn under(top: &str, children: &str) -> String {
    format!("{top}\n{}", bar(children))
}

/// One side uses in `new` what the other removes from `top`: in the new
/// condition, and in the new child next to a condition.
fn conflict_when_removed(paths: &[&str], top: &str, without: &str, read: &str) {
    let guard = format!("      {{!{read} && edit(id)}}\n");
    let child = format!("      <p title={{{read}}} />\n");
    let added = [CHILD, "      <History />\n"].concat();
    assert_conflict(
        paths,
        [&under(top, CHILD), &under(top, &guard), &under(without, &added)],
    );
    assert_conflict(
        paths,
        [
            &under(top, CHILD),
            &under(without, GUARDED),
            &under(top, &[CHILD, &child].concat()),
        ],
    );
}

const FLAGS: &str = "const flags = {\n  a: true,\n  compact: false,\n  z: true,\n};\n";

#[test]
fn a_key_of_an_object_in_the_file_that_the_other_side_removes_or_renames_conflicts() {
    for without in [
        FLAGS.replace("  compact: false,\n", ""),
        FLAGS.replace("compact", "small"),
    ] {
        for read in [
            "flags.compact",
            "flags?.compact",
            "flags['compact']",
            "('compact' in flags)",
        ] {
            conflict_when_removed(JSX, FLAGS, &without, read);
        }
    }
}

#[test]
fn an_enum_member_that_the_other_side_removes_conflicts() {
    let top = "enum Mode {\n  Full,\n  Compact,\n  Last,\n}\n";
    let without = top.replace("  Compact,\n", "");
    conflict_when_removed(&["a.tsx"], top, &without, "Mode.Compact");
    conflict_when_removed(&["a.tsx"], top, &without, "is(id, Mode.Compact)");
}

const HOOK: &str = "function useView() {\n  const all = load();\n  return {\n    a: all.a,\n    compact: all.c,\n    z: all.z,\n  };\n}\n";

#[test]
fn a_key_of_what_a_hook_in_the_file_returns_that_the_other_side_removes_conflicts() {
    let without = HOOK.replace("    compact: all.c,\n", "");
    let added = [CHILD, "      <History />\n"].concat();
    for (head, read) in [
        ("  const view = useView();\n", "view.compact"),
        // The other side leaves the name it no longer gets, which it never used.
        ("  const {a, compact} = useView();\n", "compact"),
        ("  const {a, compact: small} = useView();\n", "small"),
    ] {
        let guard = format!("      {{!{read} && edit(id)}}\n");
        let file = |top: &str, children: &str| format!("{top}\n{}", with_head(head, children));
        assert_conflict(
            JSX,
            [&file(HOOK, CHILD), &file(HOOK, &guard), &file(&without, &added)],
        );
    }
    // The side with the condition starts to take the key out itself.
    let head = "  const {compact} = useView();\n";
    let [b, o, t] = [
        format!("{HOOK}\n{}", with_head("", CHILD)),
        format!("{HOOK}\n{}", with_head(head, GUARDED)),
        format!("{without}\n{}", with_head("", &added)),
    ];
    assert_conflict(JSX, [&b, &o, &t]);
}

#[test]
fn a_removed_property_that_a_condition_looks_for_with_in_conflicts() {
    let all = ["id: string", "compact?: boolean", "last: string"];
    let [b, o, t] = [
        with_props(&all, CHILD),
        with_props(&all, "      {!('compact' in props) && edit(id)}\n"),
        with_props(
            &["id: string", "last: string"],
            &[CHILD, "      <p compact />\n"].concat(),
        ),
    ];
    assert_conflict(&["a.tsx"], [&b, &o, &t]);
}

/// The other side reads the same property itself, so it still has it.
#[test]
fn a_property_that_the_other_side_reads_too_merges() {
    let head = "  const {a} = view;\n  log(flags.compact);\n";
    let file = |children: &str| format!("{FLAGS}\n{}", with_head(head, children));
    let guard = "      {!flags.compact && edit(id)}\n";
    let [b, o, t, want] = [
        file(CHILD),
        file(guard),
        file(&[CHILD, HISTORY].concat()),
        file(&[guard, HISTORY].concat()),
    ];
    assert_clean(JSX, [&b, &o, &t], &want);
}

/// The same text, but not the same object.
#[test]
fn a_property_that_the_other_side_reads_from_something_else_conflicts() {
    let guard = "      {!flags.compact && edit(id)}\n";
    let added = [CHILD, HISTORY].concat();
    let without = FLAGS.replace("  compact: false,\n", "");
    let inner = "  const last = all.map(flags => flags.compact);\n";
    let file = |top: &str, head: &str, children: &str| {
        format!("{top}\n{}", with_head(head, children))
    };
    assert_conflict(
        JSX,
        [
            &file(FLAGS, inner, CHILD),
            &file(FLAGS, inner, guard),
            &file(&without, inner, &added),
        ],
    );
    // The side with the condition reads it from what it puts there anew.
    let [old, new] = ["old", "flags"].map(|from| {
        format!("  const view = {from};\n  log(id);\n  log(view.compact);\n")
    });
    assert_conflict(
        JSX,
        [
            &file(FLAGS, &old, CHILD),
            &file(FLAGS, &new, "      {!view.compact && edit(id)}\n"),
            &file(&without, &old, &added),
        ],
    );
}

const SAVE: &str = "      <Button\n        onClick={e => {\n          e.preventDefault();\n          save();\n        }}\n      />\n";

/// A handler the other side has on the same element gets the same event.
#[test]
fn an_event_handler_that_the_other_side_has_too_merges() {
    let long = "      <Menu>\n        <Undo />\n        <Redo />\n        <Copy />\n        <Cut />\n        <Paste />\n        <Find />\n        <Next />\n      </Menu>\n";
    let [b, o, t, want] = [
        bar(&[SAVE, long, CHILD].concat()),
        bar(&[long, SAVE, GUARDED].concat()),
        bar(&[SAVE, long, CHILD, HISTORY].concat()),
        bar(&[long, SAVE, GUARDED, HISTORY].concat()),
    ];
    assert_clean(JSX, [&b, &o, &t], &want);
}

#[test]
fn a_callback_that_reads_a_property_the_other_side_can_have_removed_conflicts() {
    conflict_between(&[SAVE, GUARDED], &[CHILD, HISTORY]);
    let list = "      <List of={users} row={x => x.name} />\n";
    let [b, o, t] = [
        bar(&["      <List of={items} row={x => x.name} />\n", CHILD].concat()),
        bar(&["      <List of={items} row={x => x.name} />\n", CHILD, list].concat()),
        bar(&["      <List of={items} row={x => x.name} />\n", GUARDED].concat()),
    ];
    assert_conflict(JSX, [&b, &o, &t]);
}

/// One side changes `top`, which `Bar` uses, to `without`. The other side adds
/// `new` to `Bar`.
fn conflict_when_callee_changes(top: &str, without: &str, new: &str) {
    let new = format!("      {new}\n");
    let undo = "      <Undo />\n";
    // The side with the new child gives it, then the side with the condition.
    for [rewriter, adder] in [
        [
            under(without, GUARDED),
            under(top, &[CHILD, &new].concat()),
        ],
        [
            under(top, &[&new, GUARDED].concat()),
            under(without, &[CHILD, undo].concat()),
        ],
    ] {
        assert_conflict(JSX, [&under(top, CHILD), &rewriter, &adder]);
    }
}

const ITEM: &str = "function Item({id, compact, children}) {\n  return <b id={id}>{compact || children}</b>;\n}\n";
const SHOW: &str = "function show(id, compact) {\n  return compact ? id : null;\n}\n";
const SHOW_KEYS: &str = "function show({id, compact}) {\n  return compact ? id : null;\n}\n";
const ITEM_OPTS: &str = "function Item({opts: {id, compact}}) {\n  return compact ? id : null;\n}\n";

#[test]
fn a_prop_the_other_side_removes_or_renames_conflicts() {
    let removed = ITEM.replace("compact, ", "").replace("compact || ", "");
    let renamed = ITEM.replace("compact", "small");
    for without in [removed, renamed] {
        for new in ["<Item compact />", "<Item compact={id} />", "{id && <Item compact />}"] {
            conflict_when_callee_changes(ITEM, &without, new);
        }
    }
}

#[test]
fn children_the_other_side_removes_conflict() {
    let without = ITEM.replace(", children", "").replace(" || children", "");
    for new in ["<Item>text</Item>", "<Item><p /></Item>", "<Item>{x => <p />}</Item>"] {
        conflict_when_callee_changes(ITEM, &without, new);
    }
}

#[test]
fn a_spread_into_a_component_that_loses_a_prop_conflicts() {
    let without = ITEM.replace("compact, ", "").replace("compact || ", "");
    conflict_when_callee_changes(ITEM, &without, "<Item {...edit} />");
}

#[test]
fn a_parameter_the_other_side_removes_conflicts() {
    let last = "function show(id) {\n  return id;\n}\n";
    let first = "function show(compact) {\n  return compact;\n}\n";
    for without in [last, first] {
        for new in ["{show(id, compact)}", "{new show(id, compact)}", "<p title={show(id, compact)} />"] {
            conflict_when_callee_changes(SHOW, without, new);
        }
    }
    conflict_when_callee_changes(SHOW, last, "{show`${id}${compact}`}");
}

#[test]
fn an_object_key_the_other_side_removes_conflicts() {
    let without = |top: &str| top.replace("id, compact", "id").replace("compact ? id : null", "id");
    conflict_when_callee_changes(SHOW_KEYS, &without(SHOW_KEYS), "{show({id, compact})}");
    for new in ["<Item opts={{compact: true}} />", "<Item opts={{id, compact}} />"] {
        conflict_when_callee_changes(ITEM_OPTS, &without(ITEM_OPTS), new);
    }
}

/// The new lines only make the object. Old ones pass it on.
#[test]
fn an_object_that_is_passed_on_later_conflicts() {
    let without = SHOW_KEYS.replace("id, compact", "id").replace("compact ? id : null", "id");
    let head = |value: &str| format!("  let opts = {value};\n  log();\n  show(opts);\n");
    let file = |top: &str, value: &str, children: &str| {
        format!("{top}\n{}", with_head(&head(value), children))
    };
    let added = [CHILD, "      <Undo />\n"].concat();
    for new in ["{compact: true}", "[{compact: true}]"] {
        for [o, t] in [
            [file(SHOW_KEYS, new, GUARDED_BY_ID), file(&without, "{}", &added)],
            [file(&without, "{}", GUARDED_BY_ID), file(SHOW_KEYS, new, &added)],
        ] {
            assert_conflict(JSX, [&file(SHOW_KEYS, "{}", CHILD), &o, &t]);
        }
    }
}

const GUARDED_BY_ID: &str = "      {id && edit(id)}\n";

/// The other side gives the same component the same prop and children, and
/// makes the same call, so it still takes them.
#[test]
fn what_the_other_side_also_passes_merges() {
    let long = "      <Menu>\n        <Undo />\n        <Redo />\n        <Copy />\n        <Cut />\n        <Paste />\n      </Menu>\n";
    for old in [
        "      <Item compact />\n",
        "      <Item opts={{size: 1}} />\n",
        "      <Item {...id} />\n",
        "      <Item>text</Item>\n",
        "      {show(id, 1)}\n",
    ] {
        let [b, o, t, want] = [
            bar(&[old, long, CHILD].concat()),
            bar(&[long, old, GUARDED].concat()),
            bar(&[old, long, CHILD, HISTORY].concat()),
            bar(&[long, old, GUARDED, HISTORY].concat()),
        ];
        assert_clean(JSX, [&b, &o, &t], &want);
    }
}

/// The same tag or text, but of another scope or with another value.
#[test]
fn what_the_other_side_passes_to_something_else_conflicts() {
    let file = |head: &str, children: &str| with_head(head, children);
    let inner = "  const list = all.map(Item => <Item compact />);\n";
    let [b, o, t] = [
        file(inner, CHILD),
        file(inner, &["      <Item compact />\n", GUARDED_BY_ID].concat()),
        file(inner, &[CHILD, "      <Undo />\n"].concat()),
    ];
    assert_conflict(JSX, [&b, &o, &t]);
}

/// The parameter list, its type and the body of one function.
fn load(names: &[&str], types: &[&str], body: &str) -> String {
    let lines = |of: &[&str]| of.iter().map(|l| format!("  {l}\n")).collect::<String>();
    format!(
        "export function load({{\n{}}}: {{\n{}}}) {{\n  return {body};\n}}\n",
        lines(names),
        lines(types)
    )
}

#[test]
fn a_removed_parameter_name_that_the_other_side_edits_or_uses_conflicts() {
    let base = load(
        &["url,", "fail,"],
        &["url: string;", "fail: () => void;"],
        "get(url, fail)",
    );
    let ours = load(&["url,"], &["url: string;"], "get(url)");
    for theirs in [
        // The removed name's type is edited.
        load(
            &["url,", "fail,"],
            &["url: string;", "fail: (e: Error) => void;"],
            "get(url, fail)",
        ),
        // The removed name is used once more.
        load(
            &["url,", "sort,", "fail,"],
            &["url: string;", "sort: string;", "fail: () => void;"],
            "get(url, fail) || fail()",
        ),
    ] {
        assert_conflict(TS, [&base, &ours, &theirs]);
    }
}

/// The other side adds a name on the line beside the removed one. Whether a
/// caller of it starts to pass the removed name is not in this unit.
#[test]
fn a_parameter_removed_next_to_an_added_one_conflicts() {
    let base = load(
        &["url,", "fail,"],
        &["url: string;", "fail: () => void;"],
        "get(url, fail)",
    );
    let ours = load(&["url,"], &["url: string;"], "get(url)");
    let theirs = load(
        &["url,", "sort,", "fail,"],
        &["url: string;", "sort: string;", "fail: () => void;"],
        "get(url, fail)",
    );
    assert_conflict(TS, [&base, &ours, &theirs]);
}

#[test]
fn an_argument_removed_next_to_an_added_one_conflicts() {
    let f = |args: &[&str]| {
        let args: String = args.iter().map(|a| format!("    {a},\n")).collect();
        format!("export function f() {{\n  return g(\n{args}  );\n}}\n")
    };
    let [b, o, t] = [f(&["a", "b", "c"]), f(&["a", "c"]), f(&["a", "b", "n", "c"])];
    assert_conflict(TS, [&b, &o, &t]);
}

const KEYS: &str = "export const ONE = 'one';\nexport const TWO = 'two';\nexport const SIX = 'six';\nexport const TEN = 'ten';\n";

#[test]
fn constants_removed_next_to_an_added_one_merge() {
    let ours = "export const ONE = 'one';\nexport const TEN = 'ten';\n";
    let theirs = KEYS.replace(
        "export const TEN",
        "export const NEW = 'new';\nexport const TEN",
    );
    let want = ours.replace(
        "export const TEN",
        "export const NEW = 'new';\nexport const TEN",
    );
    assert_clean(TS, [KEYS, ours, &theirs], &want);
}

/// One side also converts the file to CRLF, which the merge keeps.
#[test]
fn constants_removed_where_the_other_side_adds_one_and_converts_line_ends_merge() {
    let new = "export const NEW = 'new';\n";
    let ours = format!("{KEYS}{new}").replace('\n', "\r\n");
    let theirs = "export const ONE = 'one';\nexport const TEN = 'ten';\n";
    let want = format!("{theirs}{new}").replace('\n', "\r\n");
    assert_clean(TS, [KEYS, &ours, theirs], &want);
}

#[test]
fn a_removed_constant_that_the_other_side_edits_conflicts() {
    let ours = "export const ONE = 'one';\nexport const TEN = 'ten';\n";
    assert_conflict(TS, [KEYS, ours, &KEYS.replace("'two'", "'2'")]);
}

#[test]
fn a_removed_constant_that_the_other_side_starts_to_use_conflicts() {
    let ours = "export const ONE = 'one';\nexport const TEN = 'ten';\n";
    let theirs = format!("{KEYS}\nexport function f() {{\n  return TWO;\n}}\n");
    assert_conflict(TS, [KEYS, ours, &theirs]);
}

#[test]
fn a_python_import_removed_where_the_other_side_starts_to_use_it_conflicts() {
    let file = |names: &str, body: &str| {
        format!("from calc import (\n{names})\n\n\ndef test_sum():\n    assert {body}\n")
    };
    let base = file("    area,\n    total,\n    width,\n", "total(1) == area(1)");
    let ours = file("    area,\n    width,\n", "area(1) == 1");
    let theirs = format!(
        "{}\n\ndef test_more():\n    assert total(2) == 2\n",
        file("    area,\n    depth,\n    total,\n    width,\n", "total(1) == area(1)")
    );
    assert_conflict(&["a.py"], [&base, &ours, &theirs]);
}
