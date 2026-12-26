//! Both sides edit the keyword arguments of one Python call, on touching
//! lines (bead yonk-cw5k9.42): what merges by name, and what must stay a
//! conflict.
//!
//! The rule is only asked when the line merge conflicts, so each input here
//! is checked to be one that does.

use std::path::Path;
use yonk_core::line::{merge_lines_with_options, DiffAlgorithm, Labels};
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

/// Merge in both side orders, with the default diff and with the merge
/// driver's (histogram). `check` also gets whether the sides are swapped.
fn each_way([base, ours, theirs]: [&str; 3], mut check: impl FnMut(&str, bool, MergeOutcome)) {
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for swapped in [false, true] {
            let (o, t) = if swapped {
                (theirs, ours)
            } else {
                (ours, theirs)
            };
            let mut opts = MergeOptions::default();
            opts.line.diff_algorithm = diff;
            let how = format!("swapped {swapped}, {diff:?}");
            let lines = merge_lines_with_options(base, o, t, &Labels::default(), &opts.line);
            assert!(!lines.is_clean(), "{how}: no line conflict to begin with");
            let got = merge_files(Path::new("a.py"), base, o, t, &opts);
            check(&how, swapped, got.expect("merge never errors"));
        }
    }
}

/// `want` is the result as is and with the sides swapped.
fn assert_clean(texts: [&str; 3], want: [&str; 2]) {
    each_way(texts, |how, swapped, got| match got {
        MergeOutcome::Clean(text) => assert_eq!(text, want[usize::from(swapped)], "{how}"),
        MergeOutcome::Conflict { merged, .. } => panic!("{how} conflicts:\n{merged}"),
    });
}

fn assert_conflict(texts: [&str; 3]) {
    each_way(texts, |how, _, got| {
        if let MergeOutcome::Clean(text) = got {
            panic!("{how} merges clean:\n{text}");
        }
    });
}

/// A file whose `open_shop` ends in a call with these arguments. `setup` is
/// what it does first.
fn shop(setup: &[&str], args: &[&str]) -> String {
    let setup: String = setup.iter().map(|l| format!("    {l}\n")).collect();
    let args: String = args.iter().map(|a| format!("        {a},\n")).collect();
    format!(
        "from bakery import Shop, find_oven\n\n\ndef open_shop(town, street):\n    till = town.till\n{setup}    town.count += 1\n    town.shop = Shop(\n{args}    )\n    town.save()\n"
    )
}

const OVEN: &str = "oven=find_oven(\n            town, street\n        )";
const BASE: [&str; 3] = ["till=till", OVEN, "sign=\"open\""];
const OURS: [&str; 4] = ["till=till", "oven=oven", "oven_id=oven.number", "sign=\"open\""];
const THEIRS: [&str; 4] = ["till=till", "menu=menu", OVEN, "sign=\"open\""];
const FIND: &str = "oven = find_oven(town, street)";
const READ: &str = "menu = town.read_menu()";

fn base() -> String {
    shop(&[], &BASE)
}

fn ours() -> String {
    // Beside `town.count`, so that only the call conflicts.
    shop(&[], &OURS).replace("    town.count", &format!("    {FIND}\n    town.count"))
}

/// Sets `menu` in another place than [`ours`] sets `oven`.
fn with_menu(file: &str) -> String {
    let at = "    till = town.till\n";
    file.replace(at, &format!("    {READ}\n{at}"))
}

fn theirs() -> String {
    with_menu(&shop(&[], &THEIRS))
}

/// The clean example with one thing changed in each version.
fn conflict_with(edit: impl Fn(usize, String) -> String) {
    let [b, o, t] = [edit(0, base()), edit(1, ours()), edit(2, theirs())];
    assert_conflict([&b, &o, &t]);
}

/// Only the arguments differ.
fn args_conflict(base: &[&str], ours: &[&str], theirs: &[&str]) {
    assert_conflict([&shop(&[], base), &shop(&[], ours), &shop(&[], theirs)]);
}

fn args_clean(base: &[&str], ours: &[&str], theirs: &[&str], want: [&[&str]; 2]) {
    assert_clean(
        [&shop(&[], base), &shop(&[], ours), &shop(&[], theirs)],
        want.map(|w| shop(&[], w)).each_ref().map(|w| w.as_str()),
    );
}

/// What the clean example gives, whichever side is ours.
fn merged() -> String {
    let args = [
        "till=till",
        "menu=menu",
        "oven=oven",
        "oven_id=oven.number",
        "sign=\"open\"",
    ];
    with_menu(&shop(&[], &args)).replace("    town.count", &format!("    {FIND}\n    town.count"))
}

#[test]
fn a_changed_value_and_new_arguments_around_it_are_kept() {
    let want = merged();
    assert_clean([&base(), &ours(), &theirs()], [&want, &want]);
}

#[test]
fn the_same_in_a_method() {
    let [b, o, t, want] = [base(), ours(), theirs(), merged()].map(|f| in_class(&f));
    assert_clean([&b, &o, &t], [&want, &want]);
}

#[test]
fn crlf_files_keep_their_line_ends() {
    let [b, o, t, want] = [base(), ours(), theirs(), merged()].map(|f| f.replace('\n', "\r\n"));
    assert_clean([&b, &o, &t], [&want, &want]);
}

#[test]
fn new_arguments_in_one_place_are_kept_ours_first() {
    args_clean(
        &["till=till", "sign=1"],
        &["till=till", "lamp=2", "sign=5"],
        &["till=till", "door=3", "sign=1"],
        [
            &["till=till", "lamp=2", "door=3", "sign=5"],
            &["till=till", "door=3", "lamp=2", "sign=5"],
        ],
    );
}

/// Nothing but one new line each, in one place: an older check (`slid_insert`)
/// refuses that in any function, as the order would be a guess.
#[test]
fn only_a_new_argument_each_in_one_place_conflicts() {
    args_conflict(
        &["till=till", "sign=1"],
        &["till=till", "lamp=2", "sign=1"],
        &["till=till", "door=3", "sign=1"],
    );
}

#[test]
fn a_removed_and_a_new_argument_beside_it_merge() {
    let want: &[&str] = &["till=till", "lamp=2"];
    args_clean(
        &["till=till", "sign=1"],
        &["till=till"],
        &["till=till", "sign=1", "lamp=2"],
        [want, want],
    );
}

#[test]
fn different_changed_values_merge() {
    let want: &[&str] = &["town", "sign=5", "lamp=6"];
    args_clean(
        &["town", "sign=1", "lamp=2"],
        &["town", "sign=5", "lamp=2"],
        &["town", "sign=1", "lamp=6"],
        [want, want],
    );
}

#[test]
fn a_call_in_an_argument_merges() {
    let nested = |args: &[&str]| {
        let args: String = args.iter().map(|a| format!("            {a},\n")).collect();
        shop(&[], &["till=till", &format!("sign=Sign(\n{args}        )")])
    };
    let [b, o, t, want] = [
        nested(&["size=1", "color=2"]),
        nested(&["size=3", "color=2"]),
        nested(&["size=1", "color=4"]),
        nested(&["size=3", "color=4"]),
    ];
    assert_clean([&b, &o, &t], [&want, &want]);
}

#[test]
fn one_argument_changed_on_both_sides_conflicts() {
    args_conflict(&["sign=1", "lamp=2"], &["sign=3", "lamp=2"], &["sign=4", "lamp=2"]);
    // Also when the other edits would merge.
    conflict_with(|i, f| match i {
        2 => f.replace("town, street\n        )", "town, street, 2\n        )"),
        _ => f,
    });
}

#[test]
fn a_changed_and_removed_argument_conflicts() {
    args_conflict(&["sign=1", "lamp=2"], &["sign=3", "lamp=2"], &["lamp=2"]);
}

#[test]
fn an_argument_both_sides_add_conflicts() {
    args_conflict(&["sign=1"], &["sign=1", "lamp=2"], &["sign=1", "lamp=3"]);
    // The same text, but among other new arguments.
    args_conflict(
        &["sign=1"],
        &["sign=1", "door=4", "lamp=2"],
        &["sign=1", "lamp=2", "bell=5"],
    );
}

#[test]
fn a_changed_positional_argument_conflicts() {
    args_conflict(&["town", "sign=1"], &["street", "sign=1"], &["town", "sign=2"]);
    args_conflict(&["town", "sign=1"], &["town", "street", "sign=1"], &["town", "sign=2"]);
}

#[test]
fn a_star_argument_conflicts() {
    for star in ["*town.extras", "**town.extras"] {
        let changed = star.replace("extras", "rest");
        args_conflict(&[star, "sign=1"], &[&changed, "sign=1"], &[star, "sign=2"]);
        // Even an unchanged one, which can hold what a side adds.
        args_conflict(&[star, "sign=1"], &[star, "sign=3"], &[star, "sign=1", "lamp=2"]);
        args_conflict(&["sign=1"], &["sign=1", star], &["sign=1", "lamp=2"]);
    }
}

/// `file`, with each line of `open_shop` and what is above it in a class.
fn in_class(file: &str) -> String {
    let (import, def) = file.split_once("\n\n\n").unwrap();
    let body: String = def
        .lines()
        .map(|l| if l.is_empty() { "\n".to_owned() } else { format!("    {l}\n") })
        .collect();
    format!("{import}\n\n\nclass Baker:\n{body}")
}

/// The start of a function: `open_shop` reads the menu, then builds a shop.
const START: &str = "def open_shop(town, street):\n    menu = town.read_menu()\n    town.show(menu)\n";

/// `start`, then a call with these arguments.
fn small_shop(start: &str, args: &str) -> String {
    format!(
        "from bakery import Shop\n\n\n{start}    town.count += 1\n    town.shop = Shop(\n{args}    )\n    town.save()\n"
    )
}

/// Ours changes the start of the function to `start`, and `oven`. Theirs adds
/// an argument that uses the `menu` which the start set.
fn moved_start(start: &str) -> [String; 3] {
    [
        small_shop(START, "        till=1,\n        oven=2,\n"),
        small_shop(start, "        till=1,\n        oven=3,\n"),
        small_shop(START, "        till=1,\n        menu=menu,\n        oven=2,\n"),
    ]
}

#[test]
fn a_new_argument_that_uses_a_local_moved_to_a_helper_conflicts() {
    // The line that sets `menu` stays in the file, in another function.
    let helper = "    menu = town.read_menu()\n    town.show(menu)\n\n\n";
    for start in [
        format!("def show_menu(town):\n{helper}def open_shop(town, street):\n"),
        format!("def show_menu(town):\n{helper}def open_shop(town, street):\n    show_menu(town)\n"),
        format!("def show_menu(town, street):\n{helper}def open_shop(town, street):\n"),
    ] {
        let files = moved_start(&start);
        assert_conflict(files.each_ref().map(|f| f.as_str()));
        let files = files.map(|f| in_class(&f));
        assert_conflict(files.each_ref().map(|f| f.as_str()));
    }
}

/// Without the move, the same edits are merged.
#[test]
fn a_new_argument_that_uses_a_local_that_stays_merges() {
    let files = moved_start(START);
    let want = small_shop(START, "        till=1,\n        menu=menu,\n        oven=3,\n");
    assert_clean(files.each_ref().map(|f| f.as_str()), [&want, &want]);
    let files = files.map(|f| in_class(&f));
    let want = in_class(&want);
    assert_clean(files.each_ref().map(|f| f.as_str()), [&want, &want]);
}

#[test]
fn a_local_moved_out_of_the_block_of_the_call_conflicts() {
    let file = |cut: &str, set: &str, args: &str| {
        format!(
            "def run(town):\n    if town.open:\n{set}        town.show(1)\n        town.show(2)\n{cut}        town.wave(3)\n        town.wave(4)\n        town.shop = Shop(\n{args}        )\n    town.save()\n"
        )
    };
    let nested = |file: String| file.replace("if town.open:", "def first():");
    let set = "        menu = town.menu\n";
    let args = [
        "            oven=2,\n",
        "            oven=3,\n",
        "            menu=menu,\n            oven=2,\n",
    ];
    // Set in the base, or by the side that uses it.
    for before in [set, ""] {
        for cut in ["    else:\n", "    elif town.late:\n", "    if town.late:\n"] {
            assert_conflict([
                &file("", before, args[0]),
                &file(cut, before, args[1]),
                &file("", set, args[2]),
            ]);
        }
        assert_conflict([
            &nested(file("", before, args[0])),
            &nested(file("    def second():\n", before, args[1])),
            &nested(file("", set, args[2])),
        ]);
    }
}

/// A function whose `block` comes before the call.
fn run(block: &str, args: &str) -> String {
    format!(
        "def run(town):\n{block}    town.count += 1\n    town.shop = Shop(\n        till=1,\n{args}    )\n    town.save()\n"
    )
}

/// Ours changes `oven`, and the block from `blocks[0]` to `blocks[1]`. Theirs
/// adds an argument, `new`, and changes the block to `blocks[2]`.
fn edited_block(blocks: [&str; 3], new: &str) -> [String; 3] {
    [
        run(blocks[0], "        oven=2,\n"),
        run(blocks[1], "        oven=3,\n"),
        run(blocks[2], &format!("        {new},\n        oven=2,\n")),
    ]
}

fn block_conflicts(blocks: [&str; 3], new: &str) {
    let files = edited_block(blocks, new);
    assert_conflict(files.each_ref().map(|f| f.as_str()));
}

/// The block is the same in all versions, and both arguments are kept.
fn block_merges(block: &str, new: &str) {
    let files = edited_block([block; 3], new);
    let want = run(block, &format!("        {new},\n        oven=3,\n"));
    assert_clean(files.each_ref().map(|f| f.as_str()), [&want, &want]);
}

const LOCALS: &str = "    bell = 5\n    town.wave(2)\n    menu = 6\n    town.wave(3)\n";

/// What the file starts with. With a module-level `menu`, no check for unbound
/// names can refuse the merge first: it would read the wrong `menu`.
const TOPS: [&str; 2] = ["", "menu = 1\n\n\n"];

/// Ours only drops the line `menu = 6` and changes `oven`. Theirs only adds the
/// argument `new`. Also the right merge, for a `new` that doesn't use `menu`.
fn dropped_menu(top: &str, new: &str) -> ([String; 3], String) {
    let gone = LOCALS.replace("    menu = 6\n", "");
    let files = edited_block([LOCALS, &gone, LOCALS], new).map(|f| format!("{top}{f}"));
    let want = run(&gone, &format!("        {new},\n        oven=3,\n"));
    (files, format!("{top}{want}"))
}

#[test]
fn a_new_argument_that_uses_a_removed_local_conflicts() {
    for top in TOPS {
        for new in ["card=menu", "card=menu.size"] {
            let (files, _) = dropped_menu(top, new);
            assert_conflict(files.each_ref().map(|f| f.as_str()));
        }
    }
}

/// The control for the test above: only the name that `card` uses differs.
#[test]
fn a_new_argument_that_uses_another_local_than_the_removed_one_merges() {
    for top in TOPS {
        let (files, want) = dropped_menu(top, "card=bell");
        assert_clean(files.each_ref().map(|f| f.as_str()), [&want, &want]);
    }
}

const HEADS: [&str; 3] = ["if town.open:", "for day in town.days:", "with town.lock():"];
const MENU: &str = "        menu = town.menu\n";

/// A block under `head`, with `set` between its two other lines.
fn block(head: &str, set: &str) -> String {
    format!("    {head}\n        town.wave(2)\n{set}        town.wave(3)\n")
}

/// Both when all versions set `menu`, and when only theirs does.
fn scope_conflicts(was: impl Fn(&str) -> String, now: impl Fn(&str) -> String) {
    for before in [MENU, ""] {
        block_conflicts([&was(before), &now(before), &was(MENU)], "menu=menu");
    }
}

#[test]
fn a_block_turned_into_a_function_or_class_conflicts() {
    // The line that sets `menu` stays as it was.
    for head in HEADS {
        for new in ["def first():", "class First:"] {
            scope_conflicts(|set| block(head, set), |set| block(new, set));
        }
    }
}

#[test]
fn a_function_or_class_put_in_the_middle_of_a_block_conflicts() {
    for head in HEADS {
        for new in ["def first():", "class First:"] {
            let inserted = format!("    {new}\n{MENU}");
            let now = |set: &str| match set {
                "" => block(head, &format!("    {new}\n")),
                _ => block(head, &inserted),
            };
            scope_conflicts(|set| block(head, set), now);
        }
    }
}

#[test]
fn a_block_that_joins_the_function_above_it_conflicts() {
    let start = "    def first():\n        town.wave(1)\n";
    for head in HEADS {
        let was = |set: &str| format!("{start}{}", block(head, set));
        scope_conflicts(was, |set| was(set).replace(&format!("    {head}\n"), ""));
    }
}

#[test]
fn a_new_argument_that_uses_a_local_set_in_an_unchanged_block_merges() {
    for head in HEADS {
        block_merges(&block(head, MENU), "menu=menu");
    }
}

const MAKE: &str = "    def make(\n        size,\n        color=1,\n    ):\n        town.wave(2)\n        return size\n    town.wave(4)\n";

/// [`MAKE`] with its signature, its body or its decorators changed.
fn changed_makes() -> [String; 3] {
    [
        MAKE.replace("        color=1,\n", "        color=1,\n        door=2,\n"),
        MAKE.replace("town.wave(2)", "town.wave(5)"),
        format!("    @town.cached\n{MAKE}"),
    ]
}

const MAKER: &str = "    class Maker(\n        Base,\n    ):\n        size = 1\n        color = 1\n    town.wave(4)\n";

fn changed_makers() -> [String; 3] {
    [
        MAKER.replace("        Base,\n", "        Base,\n        Other,\n"),
        MAKER.replace("color = 1", "color = 2"),
        format!("    @town.cached\n{MAKER}"),
    ]
}

#[test]
fn a_new_argument_that_uses_a_changed_nested_function_or_class_conflicts() {
    for now in changed_makes() {
        block_conflicts([MAKE, &now, MAKE], "menu=make(1)");
        block_conflicts([MAKE, &now, MAKE], "menu=make");
    }
    for now in changed_makers() {
        block_conflicts([MAKER, &now, MAKER], "menu=Maker()");
    }
}

#[test]
fn a_called_nested_function_or_class_that_one_side_changed_conflicts() {
    let check = |was: &str, now: &str, name: &str| {
        let files = edited_block([was, now, was], "menu=4")
            .map(|f| f.replace("Shop(", &format!("{name}(")));
        assert_conflict(files.each_ref().map(|f| f.as_str()));
    };
    for now in changed_makes() {
        check(MAKE, &now, "make");
    }
    for now in changed_makers() {
        check(MAKER, &now, "Maker");
    }
}

#[test]
fn an_unchanged_nested_function_or_class_merges() {
    block_merges(MAKE, "menu=make(1)");
    block_merges(MAKER, "menu=Maker()");
    for (block, name) in [(MAKE, "make("), (MAKER, "Maker(")] {
        let files = edited_block([block; 3], "menu=4").map(|f| f.replace("Shop(", name));
        let want = run(block, "        menu=4,\n        oven=3,\n").replace("Shop(", name);
        assert_clean(files.each_ref().map(|f| f.as_str()), [&want, &want]);
    }
}

/// The block may change when no new argument uses what is in it.
#[test]
fn a_changed_nested_function_that_no_argument_uses_merges() {
    for now in changed_makes() {
        let files = edited_block([MAKE, &now, MAKE], "menu=4");
        let want = run(&now, "        menu=4,\n        oven=3,\n");
        assert_clean(files.each_ref().map(|f| f.as_str()), [&want, &want]);
    }
}

#[test]
fn a_new_argument_that_uses_a_name_set_in_a_changed_head_conflicts() {
    // `menu` itself is on a line that stays.
    for head in ["for menu in town.pick(\n        1\n    ):", "with town.pick(\n        1\n    ) as menu:"] {
        let start = |n: &str| {
            let head = head.replace('1', n);
            format!("def open_shop(town, street):\n    {head}\n        street.show()\n")
        };
        let [mut b, o, mut t] = moved_start(&start("5"));
        b = b.replace(START, &start("1"));
        t = t.replace(START, &start("1"));
        assert_conflict([&b, &o, &t]);
    }
}

#[test]
fn a_call_on_an_object_that_one_side_changed_conflicts() {
    let on = |f: String, maker: &str| {
        f.replace("    till = town.till\n", &format!("    till = town.till\n    maker = {maker}\n"))
            .replace("Shop(\n", "maker.make(\n")
    };
    conflict_with(|i, f| on(f, if i == 1 { "Tent()" } else { "House()" }));
    // It merges when the object stays.
    let [b, o, t, want] = [base(), ours(), theirs(), merged()].map(|f| on(f, "House()"));
    assert_clean([&b, &o, &t], [&want, &want]);
}

#[test]
fn a_removed_call_on_what_a_new_value_reads_conflicts() {
    args_conflict(
        &["sign=1", "oven=town.load()"],
        &["sign=1"],
        &["sign=1", "oven=town.load()", "last=town.last"],
    );
}

#[test]
fn a_new_argument_that_uses_a_renamed_import_or_parameter_conflicts() {
    conflict_with(|i, f| match i {
        1 => f.replace("import Shop, find_oven", "import Shop, find_oven as find"),
        2 => f.replace("menu=menu", "menu=find_oven"),
        _ => f,
    });
    conflict_with(|i, f| match i {
        1 => f.replace("street", "road"),
        2 => f.replace("menu=menu", "menu=street"),
        _ => f,
    });
}

#[test]
fn a_star_import_that_one_side_removed_conflicts() {
    conflict_with(|i, f| match i {
        1 => f,
        _ => format!("from kitchen import *\n{f}"),
    });
}

#[test]
fn a_new_argument_that_uses_a_name_set_again_conflicts() {
    conflict_with(|i, f| match i {
        1 => f.replace(FIND, &format!("{FIND}\n    till = oven.till")),
        2 => f.replace("menu=menu", "menu=till"),
        _ => f,
    });
    // `till` itself is on a line that stays.
    let split = |f: String, n: u32| {
        let at = "till = town.till";
        f.replace(at, &format!("till = town.pick(\n        {n}\n    )"))
    };
    conflict_with(|i, f| match i {
        1 => split(f, 2),
        2 => split(f, 1).replace("menu=menu", "menu=till"),
        _ => split(f, 1),
    });
}

#[test]
fn a_called_function_that_one_side_changed_conflicts() {
    let local = |f: String, params: &str| {
        f.replace("import Shop, ", "import ")
            + &format!("\n\ndef Shop({params}):\n    return dict(sign=sign)\n")
    };
    conflict_with(|i, f| match i {
        1 => local(f, "till, oven, oven_id, sign"),
        _ => local(f, "till, oven, sign, **rest"),
    });
    // Its first line stays: only the body differs.
    conflict_with(|i, f| match i {
        1 => local(f, "**rest").replace("dict(sign", "list(sign"),
        _ => local(f, "**rest"),
    });
}

#[test]
fn reordered_arguments_conflict() {
    args_conflict(
        &["sign=1", "lamp=2", "door=3"],
        &["lamp=2", "sign=1", "door=3"],
        &["sign=1", "lamp=4", "door=3"],
    );
}

#[test]
fn a_comment_in_the_list_conflicts() {
    conflict_with(|_, f| f.replace("        sign=", "        # For the street.\n        sign="));
}

#[test]
fn the_same_call_twice_conflicts() {
    conflict_with(|_, f| {
        let again = "    town.shop = Shop(\n        till=1,\n    )\n    town.save()\n";
        f + again
    });
}

#[test]
fn calls_in_the_new_values_of_both_sides_conflict() {
    args_conflict(
        &["sign=1"],
        &["sign=2", "lamp=town.next()"],
        &["sign=1", "door=street.last()"],
    );
    // One call, on what the other side's value reads.
    args_conflict(
        &["sign=1"],
        &["sign=2", "lamp=town.next()"],
        &["sign=1", "door=town.last"],
    );
}

#[test]
fn one_new_value_under_two_names_conflicts() {
    args_conflict(&["sign=1"], &["sign=2", "wait=30"], &["sign=1", "wait_s=30"]);
}

#[test]
fn odd_input_does_not_panic() {
    let shapes: [fn(String) -> String; 4] = [
        |f| f.replace("sign=\"open\"", "sign=="),
        |f| f.trim_end().trim_end_matches("town.save()").trim_end().to_owned(),
        |f| f.replace("sign=\"open\"", "sign=\"öffen\""),
        |f| f + "    town.shop = Shop()\n",
    ];
    for shape in shapes {
        let [b, o, t] = [base(), ours(), theirs()].map(shape);
        each_way([&b, &o, &t], |_, _, _| {});
    }
    // An empty list in the base, or on one side.
    args_conflict(&[], &["sign=1"], &["lamp=2"]);
    args_conflict(&["sign=1"], &[], &["sign=1", "lamp=2"]);
}

/// A file with this class line and constructor. `start` begins the function
/// that makes the `call`.
fn classes(head: &str, init: &str, start: &str, call: &str, args: &str) -> String {
    format!(
        "from bakery import Base, Other\n\n\n{head}\n    size = 1\n\n    def __init__(self, {init}):\n        self.all = (till, oven)\n\n{start}        town += 1\n        return {call}(\n            till=1,\n{args}        )\n"
    )
}

const SHOP: &str = "class Shop(Base):";
const INIT: &str = "till, oven, **kw";
const IN_CLASS: &str = "    @classmethod\n    def make(cls, town):\n";
const IN_METHOD: &str = "    def make(self, town):\n";
const IN_ALIAS: &str = "    def make(self, town):\n        kind = type(self)\n";
const OUTSIDE: &str = "\nclass Small(Shop):\n    door = 1\n\n\nif True:\n    def make(town, shop):\n";

/// Where a call can depend on a class that it doesn't name.
const CALLS: [(&str, &str); 7] = [
    (IN_CLASS, "cls"),
    (IN_METHOD, "self.__class__"),
    (IN_METHOD, "self.fill"),
    (IN_METHOD, "super().fill"),
    (IN_ALIAS, "kind"),
    (OUTSIDE, "Small"),
    (OUTSIDE, "shop.fill"),
];

/// Ours changes `oven` and what `edit` does. Theirs adds `menu`.
fn class_files(start: &str, call: &str, edit: impl Fn(String) -> String) -> [String; 3] {
    let file = |args| classes(SHOP, INIT, start, call, args);
    [
        file("            oven=2,\n"),
        edit(file("            oven=3,\n")),
        file("            menu=7,\n            oven=2,\n"),
    ]
}

#[test]
fn a_call_that_depends_on_a_class_one_side_changed_conflicts() {
    let edits: [(&str, &str); 6] = [
        ("oven, **kw", "oven"),
        ("(Base):", "(Other):"),
        ("(Base):", "(Base, metaclass=Other):"),
        ("class Shop", "@Other\nclass Shop"),
        // The class line stays, but not what its base is.
        ("import Base, Other", "import Other as Base, Other"),
        ("size = 1", "size = 2"),
    ];
    for (start, call) in CALLS {
        for (was, now) in edits {
            let files = class_files(start, call, |f| {
                assert!(f.contains(was));
                f.replacen(was, now, 1)
            });
            assert_conflict(files.each_ref().map(|f| f.as_str()));
        }
    }
}

#[test]
fn a_call_that_depends_on_an_unchanged_class_merges() {
    for (start, call) in CALLS {
        let files = class_files(start, call, |f| f);
        let args = "            menu=7,\n            oven=3,\n";
        let want = classes(SHOP, INIT, start, call, args);
        assert_clean(files.each_ref().map(|f| f.as_str()), [&want, &want]);
    }
}

/// Every edit in a constructor changes that constructor, so only its
/// signature counts there.
#[test]
fn a_call_in_a_constructor_merges_unless_its_signature_changed() {
    let start = "    def __new__(cls, town):\n";
    let files = class_files(start, "Other", |f| f);
    let args = "            menu=7,\n            oven=3,\n";
    let want = classes(SHOP, INIT, start, "Other", args);
    assert_clean(files.each_ref().map(|f| f.as_str()), [&want, &want]);
    let files = class_files(start, "Other", |f| f.replace("cls, town", "cls, town, street"));
    assert_conflict(files.each_ref().map(|f| f.as_str()));
}

#[test]
fn a_new_value_that_depends_on_a_class_one_side_changed_conflicts() {
    for value in ["cls.size", "cls(1, 2, menu=1)", "super().size"] {
        for (was, now) in [("(Base):", "(Other):"), ("oven, **kw", "oven")] {
            let files = class_files(IN_CLASS, "town.open", |f| f.replacen(was, now, 1))
                .map(|f| f.replace("menu=7", &format!("menu={value}")));
            assert_conflict(files.each_ref().map(|f| f.as_str()));
        }
    }
}

#[test]
fn a_star_import_whose_condition_one_side_changed_conflicts() {
    conflict_with(|i, f| {
        let test = if i == 1 { "NEW" } else { "OLD" };
        format!("if {test}:\n    from kitchen import *\n{f}")
    });
}
