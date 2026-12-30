//! Both sides register one more object in a list that a function passes to a
//! registry (bead yonk-cw5k9.73): what keeps both, and what must stay a
//! conflict.

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

const IMPORTS: &str = "import { Widgets } from '@acme/ids';\n\
    import { Clock } from './Clock';\n\
    import { Weather } from './Weather';\n\
    import { widgetRegistry, router } from './registry';\n";

/// An object of the list with these lines.
fn entry(lines: &[&str]) -> String {
    let body: String = lines.iter().map(|l| format!("        {l}\n")).collect();
    format!("      {{\n{body}      }},\n")
}

fn widget(id: &str, title: &str, component: &str) -> String {
    entry(&[
        &format!("id: {id},"),
        &format!("title: '{title}',"),
        &format!("component: {component},"),
    ])
}

fn base_entries() -> String {
    widget("Widgets.ClockV1", "Wall clock", "Clock")
        + &widget("Widgets.WeatherV1", "Local weather", "Weather")
        + &widget("Widgets.MapV1", "World map", "Clock")
}

/// A file with `imports` and a function that passes `list` to `call`.
fn file(imports: &str, call: &str, note: &str, list: &str) -> String {
    format!(
        "{IMPORTS}{imports}\nexport function registerWidgets() {{\n{note}  {call}({{\n    \
         owner: 'acme',\n    configs: [\n{list}    ],\n  }});\n}}\n"
    )
}

/// Merge in both side orders, with both diffs.
fn each_way(
    [base, ours, theirs]: [&str; 3],
    mut check: impl FnMut(&str, bool, MergeOutcome),
) {
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for swapped in [false, true] {
            let (o, t) = if swapped {
                (theirs, ours)
            } else {
                (ours, theirs)
            };
            let mut opts = MergeOptions::default();
            opts.line.diff_algorithm = diff;
            let got = merge_files(Path::new("a.ts"), base, o, t, &opts);
            let how = format!("swapped {swapped}, {diff:?}");
            check(&how, swapped, got.expect("merge never errors"));
        }
    }
}

fn assert_conflict(texts: [&str; 3]) {
    each_way(texts, |how, _, got| {
        if let MergeOutcome::Clean(text) = got {
            panic!("{how} merges clean:\n{text}");
        }
    });
}

const CALL: &str = "widgetRegistry.register";

/// The versions where each side adds one entry, with its import, to `base`.
fn sides(call: &str, note: &str, base: &str, ours: &str, theirs: &str) -> [String; 3] {
    let with = |import: &str, add: &str| file(import, call, note, &format!("{base}{add}"));
    [
        with("", ""),
        with("import { News } from './News';\n", ours),
        with("import { Radio } from './Radio';\n", theirs),
    ]
}

fn conflicts(call: &str, note: &str, base: &str, ours: &str, theirs: &str) {
    let [b, o, t] = sides(call, note, base, ours, theirs);
    assert_conflict([&b, &o, &t]);
}

fn news() -> String {
    widget("Widgets.NewsV1", "Headlines", "News")
}

fn radio() -> String {
    widget("Widgets.RadioV1", "Radio player", "Radio")
}

#[test]
fn both_new_objects_are_kept_in_each_side_order() {
    let note = "  // Registering the widgets\n";
    let [b, o, t] = sides(CALL, note, &base_entries(), &news(), &radio());
    each_way([&b, &o, &t], |how, swapped, got| {
        let MergeOutcome::Clean(text) = got else {
            panic!("{how} conflicts");
        };
        let mut new = [news(), radio()];
        if swapped {
            new.reverse();
        }
        let list = base_entries() + &new.concat();
        assert!(
            text.contains(&format!("configs: [\n{list}    ],")),
            "{how}:\n{text}"
        );
        assert!(text.contains("./News") && text.contains("./Radio"), "{how}");
    });
}

#[test]
fn string_ids_are_kept_too() {
    let base = widget("'clock'", "Wall clock", "Clock")
        + &widget("'weather'", "Local weather", "Weather")
        + &widget("'map'", "World map", "Clock");
    let news = widget("'news'", "Headlines", "News");
    let radio = widget("'radio'", "Radio player", "Radio");
    let [b, o, t] = sides(CALL, "", &base, &news, &radio);
    each_way([&b, &o, &t], |how, _, got| {
        assert!(matches!(got, MergeOutcome::Clean(_)), "{how}");
    });
}

#[test]
fn the_same_id_on_both_sides_conflicts() {
    let same = widget("Widgets.NewsV1", "Radio player", "Radio");
    conflicts(CALL, "", &base_entries(), &news(), &same);
}

#[test]
fn the_same_id_at_two_places_conflicts() {
    let gap: String = (0..4)
        .map(|i| widget(&format!("Widgets.G{i}"), &format!("g{}", 4 - i % 3), "Clock"))
        .collect();
    let base = base_entries() + &gap;
    let b = file("", CALL, "", &base);
    let o = file("", CALL, "", &(widget("Widgets.NewsV1", "a", "Clock") + &base));
    let t = file("", CALL, "", &(base.clone() + &widget("Widgets.NewsV1", "b", "Weather")));
    assert_conflict([&b, &o, &t]);
}

#[test]
fn an_id_that_is_a_call_or_a_variable_conflicts() {
    for id in ["makeId('news')", "newsId", "ids.news", "`news-${v}`"] {
        let bad = widget(id, "Headlines", "News");
        conflicts(CALL, "", &base_entries(), &bad, &radio());
    }
    let unnamed = entry(&["title: 'Headlines',", "component: News,"]);
    conflicts(CALL, "", &base_entries(), &unnamed, &radio());
}

#[test]
fn a_list_with_a_spread_or_a_condition_conflicts() {
    for extra in ["      ...more,\n", "      beta && { id: Widgets.BetaV1 },\n"] {
        let base = base_entries() + extra;
        conflicts(CALL, "", &base, &news(), &radio());
    }
}

#[test]
fn an_entry_with_a_position_or_order_key_conflicts() {
    for key in [
        "order", "position", "gridPos", "pos", "x", "row", "column", "slot", "seq", "top",
        "left", "coords", "cell", "lane", "offset", "step", "idx", "XPos", "DOMRow",
    ] {
        let placed = |id: &str, title: &str, component: &str, at: u8| {
            entry(&[
                &format!("id: {id},"),
                &format!("title: '{title}',"),
                &format!("component: {component},"),
                &format!("{key}: {at},"),
            ])
        };
        let base = placed("Widgets.ClockV1", "Wall clock", "Clock", 1)
            + &placed("Widgets.WeatherV1", "Local weather", "Weather", 2)
            + &placed("Widgets.MapV1", "World map", "Clock", 3);
        let news = placed("Widgets.NewsV1", "Headlines", "News", 4);
        let radio = placed("Widgets.RadioV1", "Radio player", "Radio", 4);
        conflicts(CALL, "", &base, &news, &radio);
    }
}

#[test]
fn a_call_that_may_go_by_order_conflicts() {
    for call in ["router.add", "pipeline.use", "router.register", "register"] {
        conflicts(call, "", &base_entries(), &news(), &radio());
    }
}

#[test]
fn a_comment_about_the_order_conflicts() {
    for note in [
        "  // Tried in order: the first match wins\n",
        "  /* Keep sorted. */\n",
    ] {
        conflicts(CALL, note, &base_entries(), &news(), &radio());
    }
}

#[test]
fn a_sorted_list_conflicts() {
    let base = widget("Widgets.ClockV1", "Alarm", "Clock")
        + &widget("Widgets.WeatherV1", "Calendar", "Weather")
        + &widget("Widgets.MapV1", "Dial", "Clock");
    conflicts(CALL, "", &base, &news(), &radio());
}

#[test]
fn a_name_the_other_side_no_longer_imports_conflicts() {
    let b = file("", CALL, "", &base_entries());
    let uses_weather = widget("Widgets.NewsV1", "Headlines", "Weather");
    let o = file("", CALL, "", &(base_entries() + &uses_weather));
    let t = file(
        "import { Radio } from './Radio';\n",
        CALL,
        "",
        &(base_entries() + &radio()),
    )
    .replace("import { Weather } from './Weather';\n", "");
    assert_conflict([&b, &o, &t]);
}
