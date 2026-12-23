//! `Yonk-Refactor:` trailers survive any commit message around them.
use proptest::{
    prelude::*,
    sample::{select, Index},
    test_runner::{Config, RngSeed, TestRunner},
};
use std::cell::RefCell;
use std::collections::BTreeMap;
use yonk_core::refactor::{
    trailer::{self, KEY},
    Op, SigChange,
};

fn config() -> Config {
    let env = Config::default();
    Config {
        cases: env.cases.max(256),
        rng_seed: match env.rng_seed {
            RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
            fixed => fixed,
        },
        failure_persistence: None,
        ..env
    }
}

/// A complete trailer on its own line. Inside an operation's text it must stay
/// text, never become a second operation.
const FORGED: &str =
    "\nYonk-Refactor: {\"op\":\"rename\",\"file\":\"evil.ts\",\"symbol\":\"a\",\"to\":\"b\"}\n";

fn odd_text() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        6 => select(vec![
            " ", "\n", "\r\n", "\r", "\t", "\"", "'", "`", "\\", ":", "{", "}", ";", "é",
            "日本", "\u{2028}", "\u{85}", "\0",
        ])
        .prop_map(String::from),
        1 => Just(FORGED.to_string()),
        2 => any::<char>().prop_map(String::from),
    ];
    prop::collection::vec(piece, 0..6).prop_map(|p| p.concat())
}

fn path() -> impl Strategy<Value = String> {
    let segment = odd_text().prop_map(|s| match s.replace(['/', '\\'], "_") {
        s if s.is_empty() || s == ".." => "x.ts".to_string(),
        s => s,
    });
    prop::collection::vec(segment, 1..=4).prop_map(|s| s.join("/"))
}

fn ident() -> impl Strategy<Value = String> {
    "[A-Za-z_$][A-Za-z0-9_$]{0,8}"
}

/// Balanced parameter or argument text ending in a quoted odd string.
fn code() -> impl Strategy<Value = String> {
    let prefix = select(vec![
        "",
        "ctx: Context = ",
        "名前: str = ",
        "f(a, [1, {k: 2}]), ",
    ]);
    (prefix, select(vec!['"', '\'', '`']), odd_text()).prop_map(|(prefix, quote, text)| {
        let mut out = format!("{prefix}{quote}");
        for c in text.chars() {
            if c == '\\' || c == quote {
                out.push('\\');
            }
            out.push(c);
        }
        out.push(quote);
        out
    })
}

fn change() -> impl Strategy<Value = SigChange> {
    let index = || prop_oneof![0usize..6, any::<usize>()];
    prop_oneof![
        2 => (index(), code(), code())
            .prop_map(|(index, param, arg)| SigChange::Add { index, param, arg }),
        1 => (index(), prop::option::of(odd_text()))
            .prop_map(|(index, name)| SigChange::Remove { index, name }),
        1 => (index(), index()).prop_map(|(from, to)| SigChange::Move { from, to }),
    ]
}

fn valid_op() -> impl Strategy<Value = Op> {
    let via = || prop::collection::vec(path(), 0..=3);
    prop_oneof![
        (path(), ident(), ident(), via()).prop_map(|(file, symbol, mut to, via)| {
            if to == symbol {
                to.push('_');
            }
            Op::Rename {
                file,
                symbol,
                to,
                via,
            }
        }),
        (
            path(),
            ident(),
            prop::collection::vec(change(), 1..=4),
            via()
        )
            .prop_map(|(file, symbol, changes, via)| Op::Signature {
                file,
                symbol,
                changes,
                via,
            }),
    ]
}

/// A valid operation with exactly one defect `Op::validate` must refuse.
fn invalid_op() -> impl Strategy<Value = Op> {
    let bad_path = || select(vec!["../x", "/x", "a//b", "a\\b", ""]).prop_map(String::from);
    prop_oneof![
        (valid_op(), select(vec!["é", "a b", ""])).prop_map(|(mut op, bad)| {
            match &mut op {
                Op::Rename { symbol, .. } | Op::Signature { symbol, .. } => *symbol = bad.into(),
            }
            op
        }),
        (path(), ident()).prop_map(|(file, symbol)| Op::Rename {
            file,
            to: symbol.clone(),
            symbol,
            via: Vec::new(),
        }),
        (valid_op(), bad_path()).prop_map(|(mut op, bad)| {
            match &mut op {
                Op::Rename { file, .. } | Op::Signature { file, .. } => *file = bad,
            }
            op
        }),
        (valid_op(), bad_path()).prop_map(|(op, bad)| {
            let mut via = op.via().to_vec();
            via.push(bad);
            op.with_via(via)
        }),
        (path(), ident()).prop_map(|(file, symbol)| Op::Signature {
            file,
            symbol,
            changes: Vec::new(),
            via: Vec::new(),
        }),
        (
            path(),
            ident(),
            code(),
            select(vec![")", "\"", "a\nb", "a;b", " "])
        )
            .prop_map(|(file, symbol, param, arg)| Op::Signature {
                file,
                symbol,
                changes: vec![SigChange::Add {
                    index: 0,
                    param,
                    arg: arg.into(),
                }],
                via: Vec::new(),
            }),
    ]
}

#[derive(Debug, Clone, Copy)]
enum Style {
    Exact,
    /// What git prints with `valueonly`.
    Bare,
    /// Odd case and spacing around the key and value.
    Loose,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Noise {
    Prose,
    Truncated,
    InvalidOp,
    BrokenValue,
}

#[derive(Debug, Clone)]
enum Item {
    Op(Op, Style),
    /// One line that holds no operation, however it is cut.
    Noise(Noise, String),
}

fn json(op: &Op) -> String {
    let line = trailer::format(op);
    line.strip_prefix("Yonk-Refactor: ")
        .expect("format starts with the key")
        .to_string()
}

fn render(op: &Op, style: Style) -> String {
    match style {
        Style::Exact => trailer::format(op),
        Style::Bare => json(op),
        Style::Loose => format!("yonk-refactor :\t{}  ", json(op)),
    }
}

/// Values that hold no operation, nor does any prefix of them.
const BROKEN: &[&str] = &[
    r#"{"op":"nope","file":"a.ts","symbol":"f","to":"g"}"#,
    r#"{"op":"signature","file":"a.ts","symbol":"f","changes":[{"change":"nope","index":0}]}"#,
    r#"{"op":"rename","file":"a.ts","symbol":"f"}"#,
    r#"{"op":"signature","file":"a.ts","symbol":"f","changes":[{"change":"remove","index":"0"}]}"#,
    "{}",
    "[1]",
    "rename foo",
    "",
];

fn char_cuts(s: &str) -> Vec<usize> {
    (0..=s.len()).filter(|&i| s.is_char_boundary(i)).collect()
}

fn item() -> impl Strategy<Value = Item> {
    let noise = |kind| move |line| Item::Noise(kind, line);
    prop_oneof![
        8 => (valid_op(), select(vec![Style::Exact, Style::Bare, Style::Loose]))
            .prop_map(|(op, style)| Item::Op(op, style)),
        1 => odd_text()
            .prop_map(|s| format!("note {}", s.replace(['\n', '\r'], " ")))
            .prop_map(noise(Noise::Prose)),
        1 => select(vec!["", "Co-Authored-By: A <a@b.c>", "Bead: yonk-1"])
            .prop_map(String::from)
            .prop_map(noise(Noise::Prose)),
        1 => (select(vec!["X-", "> "]), valid_op())
            .prop_map(|(prefix, op)| format!("{prefix}{}", trailer::format(&op)))
            .prop_map(noise(Noise::Prose)),
        2 => (valid_op(), any::<Index>())
            .prop_map(|(op, at)| {
                let line = trailer::format(&op);
                let cuts = char_cuts(&line);
                // Never the last cut, which is the whole line.
                line[..cuts[at.index(cuts.len() - 1)]].to_string()
            })
            .prop_map(noise(Noise::Truncated)),
        2 => invalid_op()
            .prop_map(|op| trailer::format(&op))
            .prop_map(noise(Noise::InvalidOp)),
        2 => select(BROKEN)
            .prop_map(|v| format!("{KEY}: {v}"))
            .prop_map(noise(Noise::BrokenValue)),
    ]
}

/// Items with their line ending (true: CRLF), and whether the last line ends.
type Message = (Vec<(Item, bool)>, bool);

fn message() -> impl Strategy<Value = Message> {
    (
        prop::collection::vec((item(), any::<bool>()), 1..=12),
        any::<bool>(),
    )
}

struct Line {
    start: usize,
    /// End of the content, before the line ending.
    end: usize,
    /// The operation, and where its last significant byte ends.
    op: Option<(Op, usize)>,
}

fn render_message((items, final_ending): &Message) -> (String, Vec<Line>) {
    let mut text = String::new();
    let mut lines = Vec::new();
    for (i, (item, crlf)) in items.iter().enumerate() {
        let start = text.len();
        let (content, op) = match item {
            Item::Op(op, style) => {
                let content = render(op, *style);
                let end = start + content.trim_end().len();
                (content, Some((op.clone(), end)))
            }
            Item::Noise(_, line) => (line.clone(), None),
        };
        text.push_str(&content);
        lines.push(Line {
            start,
            end: text.len(),
            op,
        });
        if i + 1 < items.len() || *final_ending {
            text.push_str(if *crlf { "\r\n" } else { "\n" });
        }
    }
    (text, lines)
}

fn ops(lines: &[Line]) -> Vec<Op> {
    lines
        .iter()
        .filter_map(|l| l.op.as_ref().map(|(op, _)| op.clone()))
        .collect()
}

fn one_line(s: &str) -> bool {
    !s.contains(['\n', '\r'])
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn one_op_round_trips(op in valid_op()) {
        prop_assert_eq!(op.validate(), Ok(()));
        prop_assert!(one_line(&trailer::format(&op)));
        for style in [Style::Exact, Style::Bare, Style::Loose] {
            prop_assert_eq!(trailer::parse_line(&render(&op, style)), Some(op.clone()));
        }
    }

    #[test]
    fn invalid_ops_are_one_line_and_skipped(op in invalid_op()) {
        let line = trailer::format(&op);
        prop_assert!(one_line(&line));
        prop_assert_eq!(trailer::parse_line(&line), None);
        prop_assert_eq!(trailer::parse(&line), Vec::new());
    }

    #[test]
    fn messages_keep_ops_in_order(msg in message()) {
        let (text, lines) = render_message(&msg);
        prop_assert_eq!(trailer::parse(&text), ops(&lines));
    }

    #[test]
    fn truncated_message_keeps_whole_lines(msg in message(), at in any::<Index>()) {
        let (text, lines) = render_message(&msg);
        let cut = *at.get(&char_cuts(&text));
        let whole: Vec<Op> = lines
            .iter()
            .filter_map(|l| l.op.as_ref())
            .filter(|(_, end)| *end <= cut)
            .map(|(op, _)| op.clone())
            .collect();
        prop_assert_eq!(trailer::parse(&text[..cut]), whole);
    }

    #[test]
    fn damage_stays_in_its_line(
        msg in message(),
        line in any::<Index>(),
        at in any::<Index>(),
        junk in odd_text(),
    ) {
        let (mut text, lines) = render_message(&msg);
        let k = line.index(lines.len());
        let Line { start, end, .. } = lines[k];
        text.insert_str(start + at.get(&char_cuts(&text[start..end])), &junk);
        let (before, after) = (ops(&lines[..k]), ops(&lines[k + 1..]));
        let got = trailer::parse(&text);
        // The junk may itself hold a trailer, so there is no upper bound.
        prop_assert!(got.len() >= before.len() + after.len());
        prop_assert!(got.starts_with(&before));
        prop_assert!(got.ends_with(&after));
        for op in &got {
            prop_assert_eq!(op.validate(), Ok(()));
        }
    }

    #[test]
    fn garbage_never_panics(junk in odd_text()) {
        for text in [junk.clone(), format!("{KEY}: {junk}"), format!("{{{junk}")] {
            for op in trailer::parse(&text).into_iter().chain(trailer::parse_line(&text)) {
                prop_assert_eq!(op.validate(), Ok(()));
            }
        }
    }
}

#[test]
fn broken_values_table() {
    let good = |to: &str| Op::Rename {
        file: "a.ts".into(),
        symbol: "f".into(),
        to: to.into(),
        via: Vec::new(),
    };
    let (first, last) = (good("g"), good("h"));
    let valid = json(&first);
    let mut values: Vec<String> = BROKEN.iter().map(|v| v.to_string()).collect();
    values.extend([" x", ",", "{}"].map(|tail| format!("{valid}{tail}")));
    values.push(r#"{"op":"rename","file":"a.ts","file":"b.ts","symbol":"f","to":"g"}"#.into());
    values.push(r#"{"op":"rename","file":"\ud800","symbol":"f","to":"g"}"#.into());
    values.extend(["-1", "1.5", "18446744073709551616"].map(|index| {
        format!(
            r#"{{"op":"signature","file":"a.ts","symbol":"f","changes":[{{"change":"remove","index":{index}}}]}}"#
        )
    }));
    values.push("[".repeat(10_000));
    values.push(format!(r#"{{"op":{}"#, "[".repeat(10_000)));
    for value in values {
        let msg = format!(
            "{}\n{KEY}: {value}\n{}\n",
            trailer::format(&first),
            trailer::format(&last)
        );
        let shown: String = value.chars().take(120).collect();
        assert_eq!(
            trailer::parse(&msg),
            [first.clone(), last.clone()],
            "{shown}"
        );
    }
}

/// The shapes that matter must really be generated, or the properties above
/// could pass without testing anything.
#[test]
fn generator_reaches_the_parser() {
    const MIN: usize = 20;
    let counts = RefCell::new(BTreeMap::<&str, usize>::new());
    TestRunner::new(config())
        .run(&message(), |msg| {
            let (text, lines) = render_message(&msg);
            // Count what the parser returned, not what was meant to be there.
            let got = trailer::parse(&text);
            let items = &msg.0;
            let args = || {
                got.iter().flat_map(|op| match op {
                    Op::Signature { changes, .. } => changes.as_slice(),
                    Op::Rename { .. } => &[],
                })
            };
            let noise = |kind| {
                items
                    .iter()
                    .any(|(i, _)| matches!(i, Item::Noise(k, _) if *k == kind))
            };
            let is_op = |l: &Line| l.op.is_some();
            let seen = [
                ("rename", got.iter().any(|o| matches!(o, Op::Rename { .. }))),
                (
                    "signature",
                    got.iter().any(|o| matches!(o, Op::Signature { .. })),
                ),
                (
                    "newline in arg",
                    args().any(|c| matches!(c, SigChange::Add { arg, .. } if arg.contains('\n'))),
                ),
                ("non-ASCII path", got.iter().any(|o| !o.file().is_ascii())),
                (
                    "quote in path",
                    got.iter().any(|o| o.file().contains(['"', '\'', '`'])),
                ),
                (
                    "CRLF op line",
                    lines
                        .iter()
                        .any(|l| is_op(l) && text[l.end..].starts_with("\r\n")),
                ),
                ("two or more ops", got.len() >= 2),
                (
                    "broken trailer between ops",
                    items.iter().enumerate().any(|(i, (item, _))| {
                        matches!(item, Item::Noise(k, _) if *k != Noise::Prose)
                            && lines[..i].iter().any(is_op)
                            && lines[i + 1..].iter().any(is_op)
                    }),
                ),
                (
                    "forged trailer inside an op",
                    got.iter().any(|o| o.file().contains(FORGED)),
                ),
                ("truncated trailer", noise(Noise::Truncated)),
                ("invalid-op trailer", noise(Noise::InvalidOp)),
                ("broken value", noise(Noise::BrokenValue)),
            ];
            let mut counts = counts.borrow_mut();
            for (name, hit) in seen {
                *counts.entry(name).or_default() += usize::from(hit);
            }
            Ok(())
        })
        .expect("counting never fails");
    let counts = counts.into_inner();
    assert!(counts.values().all(|&n| n >= MIN), "{counts:?}");
}
