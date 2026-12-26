//! Key-by-key merge of TS/JS objects with a comment above every key (bead
//! yonk-cw5k9.71).

use std::path::Path;
use yonk_core::merge::merge_files_report;
use yonk_core::{MergeOptions, MergeOutcome};

fn merge(base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    merge_files_report(
        Path::new("signals.ts"),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .expect("merge never errors")
    .outcome
}

/// An object holding `inside`, as a generator writes it.
fn object(inside: &str) -> String {
    format!("export const Signals = {{\n{inside}}} as const;\n")
}

/// An object of keys, each with a block comment above it.
fn table(keys: &[&str]) -> String {
    let entries = keys.iter().map(|k| entry(k, &format!("About {k}"), k));
    object(&entries.collect::<String>())
}

fn entry(key: &str, comment: &str, value: &str) -> String {
    format!("  /** {comment} */\n  {key}: \"{value}\",\n")
}

/// Merges in both side orders: `[ours <- theirs, theirs <- ours]`.
fn both(base: &str, ours: &str, theirs: &str) -> [MergeOutcome; 2] {
    [merge(base, ours, theirs), merge(base, theirs, ours)]
}

fn assert_clean(name: &str, [base, ours, theirs]: [&str; 3], want: [&str; 2]) {
    let want = want.map(|w| MergeOutcome::Clean(w.to_owned()));
    assert_eq!(both(base, ours, theirs), want, "{name}");
}

fn assert_conflict(name: &str, base: &str, ours: &str, theirs: &str) {
    for got in both(base, ours, theirs) {
        assert!(
            matches!(got, MergeOutcome::Conflict { .. }),
            "{name}: want a conflict, got {got:?}"
        );
    }
}

/// Between sorted keys the additions are sorted, whichever side is ours.
#[test]
fn sorted_keys_stay_sorted() {
    let cases: [(&str, [&[&str]; 4]); 5] = [
        (
            "middle",
            [
                &["Alarm", "Beacon", "Siren", "Torch"],
                &["Alarm", "Beacon", "Lamp", "Siren", "Torch"],
                &["Alarm", "Beacon", "Horn", "Siren", "Torch"],
                &["Alarm", "Beacon", "Horn", "Lamp", "Siren", "Torch"],
            ],
        ),
        (
            "end",
            [
                &["Alarm", "Beacon"],
                &["Alarm", "Beacon", "Lamp"],
                &["Alarm", "Beacon", "Horn"],
                &["Alarm", "Beacon", "Horn", "Lamp"],
            ],
        ),
        (
            "start",
            [
                &["Siren", "Torch"],
                &["Lamp", "Siren", "Torch"],
                &["Horn", "Siren", "Torch"],
                &["Horn", "Lamp", "Siren", "Torch"],
            ],
        ),
        (
            "interleaved, and one side also removes a key",
            [
                &["Alarm", "Beacon", "Siren", "Torch"],
                &["Beacon", "Gong", "Lamp", "Siren", "Torch"],
                &["Alarm", "Beacon", "Horn", "Siren", "Torch"],
                &["Beacon", "Gong", "Horn", "Lamp", "Siren", "Torch"],
            ],
        ),
        (
            "keys far from the place are not sorted",
            [
                &["Zebra", "Alarm", "Beacon", "Siren", "Torch", "Cone"],
                &["Zebra", "Alarm", "Beacon", "Lamp", "Siren", "Torch", "Cone"],
                &["Zebra", "Alarm", "Beacon", "Horn", "Siren", "Torch", "Cone"],
                &[
                    "Zebra", "Alarm", "Beacon", "Horn", "Lamp", "Siren", "Torch", "Cone",
                ],
            ],
        ),
    ];
    for (name, versions) in cases {
        let [base, ours, theirs, want] = versions.map(table);
        assert_clean(name, [&base, &ours, &theirs], [&want, &want]);
    }
}

/// Elsewhere ours comes first, as without comments.
#[test]
fn unsorted_keys_put_ours_first() {
    let cases: [(&str, [&[&str]; 5]); 3] = [
        (
            "base is not sorted",
            [
                &["Torch", "Alarm"],
                &["Torch", "Alarm", "Lamp"],
                &["Torch", "Alarm", "Horn"],
                &["Torch", "Alarm", "Lamp", "Horn"],
                &["Torch", "Alarm", "Horn", "Lamp"],
            ],
        ),
        (
            "one side adds out of order",
            [
                &["Beacon", "Siren"],
                &["Beacon", "Siren", "Alarm"],
                &["Beacon", "Siren", "Torch"],
                &["Beacon", "Siren", "Alarm", "Torch"],
                &["Beacon", "Siren", "Torch", "Alarm"],
            ],
        ),
        (
            "one base key says nothing about the order",
            [
                &["Alarm"],
                &["Alarm", "Lamp"],
                &["Alarm", "Horn"],
                &["Alarm", "Lamp", "Horn"],
                &["Alarm", "Horn", "Lamp"],
            ],
        ),
    ];
    for (name, versions) in cases {
        let [base, ours, theirs, one, other] = versions.map(table);
        assert_clean(name, [&base, &ours, &theirs], [&one, &other]);
    }
}

#[test]
fn comment_moves_with_its_key() {
    let base = table(&["Alarm", "Beacon"]);
    // One side edits a comment and adds a key, the other adds a key there.
    let ours = object(&(entry("Alarm", "About Alarm", "Alarm") + &entry("Beacon", "Blinks", "Beacon")
        + &entry("Horn", "Loud", "Horn")));
    let theirs = table(&["Alarm", "Beacon", "Lamp"]);
    let want = ours.replace("} as", &(entry("Lamp", "About Lamp", "Lamp") + "} as"));
    assert_clean("comment edit", [&base, &ours, &theirs], [&want, &want]);

    // The same key with the same comment is kept once.
    let ours = table(&["Alarm", "Beacon", "Horn", "Lamp"]);
    let theirs = table(&["Alarm", "Beacon", "Horn", "Siren"]);
    let want = table(&["Alarm", "Beacon", "Horn", "Lamp", "Siren"]);
    assert_clean("same key", [&base, &ours, &theirs], [&want, &want]);

    // Several comments directly above a key all belong to it.
    let lines = |keys: &[&str]| {
        let entries = keys.iter().map(|k| {
            format!("  // {k}\n  // eslint-disable-next-line camelcase\n  {k}: 1,\n")
        });
        object(&entries.collect::<String>())
    };
    let [base, ours, theirs, want] = [
        &["a_a", "b_b"][..],
        &["a_a", "b_b", "d_d"],
        &["a_a", "b_b", "c_c"],
        &["a_a", "b_b", "c_c", "d_d"],
    ]
    .map(lines);
    assert_clean("line comments", [&base, &ours, &theirs], [&want, &want]);
}

/// Each side adds a key at the end of an object that starts with `inside`.
fn assert_adds_conflict(name: &str, inside: &str) {
    let base = object(inside);
    let ours = object(&format!("{inside}{}", entry("Lamp", "Shines", "lamp")));
    let theirs = object(&format!("{inside}{}", entry("Horn", "Loud", "horn")));
    assert_conflict(name, &base, &ours, &theirs);
}

/// A comment that may be about more than the key below it.
#[test]
fn comment_not_of_one_key_conflicts() {
    let alarm = entry("Alarm", "Rings", "alarm");
    let beacon = entry("Beacon", "Blinks", "beacon");
    let cases = [
        ("blank line below", format!("  // Sound\n\n{alarm}{beacon}")),
        ("blank line between comments", format!("  // Sound\n\n{alarm}")),
        ("blank line above", format!("{alarm}\n{beacon}")),
        (
            "blank line above and below",
            format!("{alarm}\n  // Light\n\n  Beacon: \"beacon\",\n"),
        ),
        (
            "only the first key has a comment",
            format!("{alarm}  Beacon: \"beacon\",\n"),
        ),
        (
            "only a later key has a comment",
            format!("  Alarm: \"alarm\",\n{beacon}"),
        ),
        (
            "trailing comment",
            format!("  /** Rings */\n  Alarm: \"alarm\", // loud\n{beacon}"),
        ),
        (
            "comment on the key's line",
            format!("{alarm}  /* Blinks */ Beacon: \"beacon\",\n"),
        ),
        ("region", format!("  // #region sound\n{alarm}{beacon}")),
        ("bare region", format!("  //region sound\n{alarm}{beacon}")),
        (
            "lint range",
            format!("  /* eslint-disable camelcase */\n{alarm}{beacon}"),
        ),
        ("comment below the last key", format!("{alarm}  // more\n")),
    ];
    for (name, inside) in cases {
        assert_adds_conflict(name, &inside);
    }
}

#[test]
fn comment_changed_by_both_conflicts() {
    let base = table(&["Alarm", "Beacon"]);
    let [ours, theirs] = ["Blinks", "Flashes"].map(|c| base.replace("About Beacon", c));
    assert_conflict("same line", &base, &ours, &theirs);

    // Different lines of one comment. Both sides also add a key, or the line
    // merge would be clean before any key is looked at.
    let block = "  /**\n   * One\n   * Two\n   * Three\n   * Four\n   * Five\n   */\n  Alarm: 1,\n";
    let base = object(&format!("{block}{}", entry("Beacon", "Blinks", "b")));
    let ours = base
        .replace("One", "First")
        .replace("} as", &(entry("Horn", "Loud", "h") + "} as"));
    let theirs = base
        .replace("Five", "Last")
        .replace("} as", &(entry("Lamp", "Shines", "l") + "} as"));
    assert_conflict("different lines", &base, &ours, &theirs);
}

#[test]
fn one_key_two_ways_conflicts() {
    let two = table(&["Alarm", "Beacon"]);
    let with = |more: &str| two.replace("} as", &format!("{more}}} as"));
    let cases = [
        (
            "added with different values",
            two.clone(),
            with(&entry("Horn", "Loud", "one")),
            with(&entry("Horn", "Loud", "two")),
        ),
        (
            "added with different comments",
            two.clone(),
            with(&entry("Horn", "Loud", "horn")),
            with(&entry("Horn", "Very loud", "horn")),
        ),
        (
            "comment edited, value edited",
            two.clone(),
            two.replace("About Beacon", "Blinks"),
            two.replace("\"Beacon\"", "\"beacon\""),
        ),
        (
            "removed, comment edited",
            two.clone(),
            table(&["Alarm"]),
            two.replace("About Beacon", "Blinks"),
        ),
        (
            "renamed two ways",
            two.clone(),
            two.replace("Beacon: ", "Blinker: "),
            two.replace("Beacon: ", "Flasher: "),
        ),
        (
            "renamed two ways, comment included",
            two.clone(),
            table(&["Alarm", "Blinker"]),
            table(&["Alarm", "Flasher"]),
        ),
    ];
    for (name, base, ours, theirs) in cases {
        assert_conflict(name, &base, &ours, &theirs);
    }
}

/// A key with several line comments above it.
fn lines(key: &str, comments: &[&str]) -> String {
    let comments: String = comments.iter().map(|c| format!("  // {c}\n")).collect();
    format!("{comments}  {key}: \"{key}\",\n")
}

/// Merges the entries of the three versions, where each side also adds a key at
/// the end: git conflicts there, so the line merge can't settle it first.
fn assert_heading_conflicts(name: &str, [base, ours, theirs]: [&[String]; 3]) {
    let end = lines("Yard", &["Yard doc"]) + &lines("Zeal", &["Zeal doc"]);
    let side = |entries: &[String], more: &str| {
        let more = if more.is_empty() {
            String::new()
        } else {
            lines(more, &[&format!("{more} doc")])
        };
        object(&(entries.concat() + &end + &more))
    };
    let (base, ours, theirs) = (side(base, ""), side(ours, "Zip"), side(theirs, "Zoo"));
    assert_conflict(name, &base, &ours, &theirs);
}

/// A comment that goes from one key to another is a heading or a marker; the
/// other side's key must not land on its wrong side.
#[test]
fn heading_or_marker_that_changes_keys_conflicts() {
    let doc = |key: &str| lines(key, &[&format!("{key} doc")]);
    let under = |mark: &str, key: &str| lines(key, &[mark, &format!("{key} doc")]);
    let alarm = || doc("Alarm");
    for mark in ["Lights", "END sounds"] {
        let base = [alarm(), under(mark, "Lamp"), doc("Torch")];
        let below = [alarm(), under(mark, "Bulb"), doc("Lamp"), doc("Torch")];
        let above = [alarm(), doc("Horn"), under(mark, "Lamp"), doc("Torch")];
        assert_heading_conflicts(mark, [&base, &below, &above]);

        // The other side adds nothing near it.
        assert_heading_conflicts(mark, [&base, &below, &base]);

        // Its key is removed, and the heading stays for the next one.
        let removed = [alarm(), under(mark, "Torch")];
        assert_heading_conflicts(mark, [&base, &removed, &base]);
        assert_heading_conflicts(mark, [&base, &removed, &above]);

        // Reworded on the way, as an extra comment and as the only one.
        let reworded = [
            alarm(),
            under("Reworded", "Bulb"),
            doc("Lamp"),
            doc("Torch"),
        ];
        assert_heading_conflicts(mark, [&base, &reworded, &above]);
        let base = [alarm(), lines("Lamp", &[mark])];
        let reworded = [alarm(), lines("Bulb", &["Reworded"]), doc("Lamp")];
        let above = [alarm(), doc("Horn"), lines("Lamp", &[mark])];
        assert_heading_conflicts(mark, [&base, &reworded, &above]);
    }
}

/// A new heading over several new keys: the other side's key isn't one of them.
#[test]
fn new_group_is_not_split() {
    let doc = |key: &str| lines(key, &[&format!("{key} doc")]);
    let first = || lines("Lamp", &["Added for v2", "Lamp doc"]);
    let base = [doc("Alarm"), doc("Torch")];
    let group = [doc("Alarm"), first(), doc("Moon"), doc("Torch")];
    let one = [doc("Alarm"), doc("Mast"), doc("Torch")];
    assert_heading_conflicts("same place", [&base, &group, &one]);

    // The key between the two places is gone on one side.
    let base = [doc("Alarm"), doc("Kite"), doc("Torch")];
    let one = [doc("Alarm"), doc("Kite"), doc("Mast"), doc("Torch")];
    assert_heading_conflicts("removed key between", [&base, &group, &one]);
}

/// A heading that stays on its key is no obstacle.
#[test]
fn heading_that_stays_merges() {
    let doc = |key: &str| lines(key, &[&format!("{key} doc")]);
    let version = |new: &[&str]| {
        let new: String = new.iter().map(|k| doc(k)).collect();
        let lamp = lines("Lamp", &["Lights", "Lamp doc"]);
        object(&(doc("Alarm") + &doc("Bell") + &new + &lamp + &doc("Torch")))
    };
    let want = version(&["Gong", "Horn"]);
    assert_clean(
        "both above the heading",
        [&version(&[]), &version(&["Horn"]), &version(&["Gong"])],
        [&want, &want],
    );
}

/// The conflict is on the one key; the rest merges around it.
#[test]
fn conflict_is_on_the_key_only() {
    let base = table(&["Alarm", "Beacon"]);
    let side = |value: &str, other: &str| {
        let more = entry("Horn", "Loud", value) + &entry(other, "New", other);
        base.replace("} as", &(more + "} as"))
    };
    let got = merge(&base, &side("one", "Siren"), &side("two", "Lamp"));
    let want = "\
export const Signals = {
  /** About Alarm */
  Alarm: \"Alarm\",
  /** About Beacon */
  Beacon: \"Beacon\",
<<<<<<< ours
  /** Loud */
  Horn: \"one\",
=======
  /** Loud */
  Horn: \"two\",
>>>>>>> theirs
  /** New */
  Lamp: \"Lamp\",
  /** New */
  Siren: \"Siren\",
} as const;
";
    assert_eq!(
        got,
        MergeOutcome::Conflict {
            merged: want.to_owned(),
            conflicts: 1
        }
    );
}

#[test]
fn odd_layouts_do_not_panic() {
    let crlf = |keys: &[&str]| table(keys).replace('\n', "\r\n");
    let want = crlf(&["Alarm", "Beacon", "Horn", "Lamp"]);
    assert_clean(
        "crlf",
        [
            &crlf(&["Alarm", "Beacon"]),
            &crlf(&["Alarm", "Beacon", "Lamp"]),
            &crlf(&["Alarm", "Beacon", "Horn"]),
        ],
        [&want, &want],
    );
    let (ours, theirs) = (table(&["Lamp"]), table(&["Horn"]));
    for base in ["", "  // nothing yet\n", "  /* é */ // ü\n"] {
        for got in both(&object(base), &ours, &theirs) {
            let text = match &got {
                MergeOutcome::Clean(text) => text,
                MergeOutcome::Conflict { merged, .. } => merged,
            };
            assert!(text.contains("Lamp") && text.contains("Horn"), "{got:?}");
        }
    }
    let only = object("  // nothing yet\n");
    assert_eq!(merge(&only, &only, &ours), MergeOutcome::Clean(ours.clone()));
}
