//! Check that commit trailers survive append and parse, and that prose, the
//! subject and earlier paragraphs are never read as trailers.
use proptest::{
    prelude::*,
    sample::{select, Index},
    test_runner::{Config, RngSeed},
};
use yonk_core::trailers::{
    append, format as format_trailers, intent_of, one_line, parse, Trailers,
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

const PROSE_LINE: &str = "see the docs, ok";

fn subject() -> impl Strategy<Value = String> {
    select(vec![
        "cap the total",
        "é✓ naïve 合計",
        "fix: x",
        "Yonk-Intent: x",
        "Bead: subject",
        "a\rb",
    ])
    .prop_map(str::to_owned)
}

/// Trailers that are not Yonk's.
fn foreign_block() -> impl Strategy<Value = String> {
    let line = select(vec![
        "Co-Authored-By: A <a@x>",
        "signed-off-by: é",
        "Key:",
        "Co-Authored-By: A\n  <a@x>",
    ]);
    prop::collection::vec(line, 1..4).prop_map(|l| l.join("\n"))
}

/// Yonk trailers, each with a non-empty value.
fn yonk_block() -> impl Strategy<Value = String> {
    let key = select(vec![
        "Yonk-Entities",
        "yonk-entities",
        "Yonk-Intent",
        "YONK-INTENT",
        "Bead",
        "bEAD",
    ]);
    let value = select(vec![" fake", " é✓", " a\n  b", "\n\tnext", " a\rb"]);
    prop::collection::vec((key, value), 1..4).prop_map(|lines| {
        let lines: Vec<_> = lines.iter().map(|(k, v)| format!("{k}:{v}")).collect();
        lines.join("\n")
    })
}

/// A paragraph with one line that is no trailer among lines that look like one.
fn prose() -> impl Strategy<Value = String> {
    let line = select(vec!["Key: value", "Yonk-Intent: fake", "Bead: fake"]);
    (prop::collection::vec(line, 0..4), any::<Index>()).prop_map(|(mut lines, at)| {
        lines.insert(at.index(lines.len() + 1), PROSE_LINE);
        lines.join("\n")
    })
}

/// Yonk trailers quoted as an indented example.
fn indented() -> impl Strategy<Value = String> {
    (select(vec![" ", "    ", "\t"]), yonk_block()).prop_map(|(i, b)| format!("{i}{b}"))
}

fn separator() -> impl Strategy<Value = &'static str> {
    select(vec!["\n\n", "\n  \n", "\n\n\n"])
}

fn leading() -> impl Strategy<Value = &'static str> {
    select(vec!["", "", "\n", " \t\n\n"])
}

fn trailing() -> impl Strategy<Value = &'static str> {
    select(vec!["", "\n", "  \n", "\n\n \t\n"])
}

/// Join paragraphs, with blank lines around them and maybe CRLF endings.
fn assemble(paragraphs: impl Strategy<Value = Vec<String>>) -> impl Strategy<Value = String> {
    (
        paragraphs,
        prop::collection::vec(separator(), 5),
        leading(),
        trailing(),
        any::<bool>(),
    )
        .prop_map(|(paragraphs, separators, leading, trailing, crlf)| {
            let mut m = leading.to_owned();
            for (i, p) in paragraphs.iter().enumerate() {
                if i > 0 {
                    m.push_str(separators[i - 1]);
                }
                m.push_str(p);
            }
            m.push_str(trailing);
            if crlf {
                m = m.replace('\n', "\r\n");
            }
            m
        })
}

/// A last paragraph that holds no Yonk trailers.
fn last() -> impl Strategy<Value = String> {
    prop_oneof![foreign_block(), prose(), indented()]
}

/// A message with a subject and without Yonk trailers.
fn message() -> impl Strategy<Value = String> {
    let middle = prop_oneof![foreign_block(), yonk_block(), prose(), indented()];
    let full = (subject(), prop::collection::vec(middle, 0..4), last()).prop_map(
        |(subject, middle, last)| {
            let mut all = vec![subject];
            all.extend(middle);
            all.push(last);
            all
        },
    );
    assemble(prop_oneof![1 => subject().prop_map(|s| vec![s]), 4 => full])
}

fn blank() -> impl Strategy<Value = String> {
    "[ \t\r\n\u{a0}]{0,8}"
}

fn garbage() -> impl Strategy<Value = String> {
    "[:, \t\r\né✓A-Za-z-]{0,40}"
}

fn value() -> impl Strategy<Value = String> {
    let piece = select(vec![
        "a.py::f", "é✓", ":", "Bead: x", ",", ", ", " ", "\n", "\r\n", "\t", "\u{a0}",
    ]);
    prop::collection::vec(piece, 0..6).prop_map(|p| p.concat())
}

fn entity() -> impl Strategy<Value = String> {
    prop_oneof![
        3 => select(vec!["a.py::f", " a.py::f\n", "b.ts::C.m", "é.go::✓", "", " \n"])
            .prop_map(str::to_owned),
        // `format` rules out ", " in a name, also once it is on one line.
        1 => value().prop_filter("holds the separator", |e| !one_line(e).contains(", ")),
    ]
}

fn trailers() -> impl Strategy<Value = Trailers> {
    (
        prop::collection::vec(entity(), 0..6),
        prop::option::of(value()),
        prop::option::of(value()),
    )
        .prop_map(|(entities, intent, bead)| Trailers {
            entities,
            intent,
            bead,
        })
}

/// What `t` must read back as.
fn normalized(t: &Trailers) -> Trailers {
    let clean = |v: &String| Some(one_line(v)).filter(|v| !v.is_empty());
    let mut entities = Vec::new();
    for e in t.entities.iter().filter_map(clean) {
        if !entities.contains(&e) {
            entities.push(e);
        }
    }
    Trailers {
        entities,
        intent: t.intent.as_ref().and_then(clean),
        bead: t.bead.as_ref().and_then(clean),
    }
}

fn check_intent(m: &str) -> Result<(), TestCaseError> {
    let intent = intent_of(m);
    prop_assert_eq!(intent.is_none(), m.trim().is_empty(), "{:?}", m);
    if let Some(i) = intent {
        prop_assert!(!i.contains(['\n', '\r']), "{:?} from {:?}", i, m);
    }
    Ok(())
}

/// A char boundary of `s`, its end included.
fn boundary(s: &str, at: Index) -> usize {
    let mut all: Vec<usize> = s.char_indices().map(|(i, _)| i).collect();
    all.push(s.len());
    all[at.index(all.len())]
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn round_trip(m in message(), t in trailers()) {
        prop_assert_eq!(parse(&m), Trailers::default(), "{:?}", m);
        let out = append(&m, &t);
        prop_assert_eq!(parse(&out), normalized(&t), "{:?}", out);
    }

    #[test]
    fn append_keeps_the_message(
        m in prop_oneof![4 => message(), 1 => blank()],
        t in trailers(),
    ) {
        let out = append(&m, &t);
        let body = m.trim_end();
        let lines = format_trailers(&t);
        prop_assert!(out.starts_with(body), "{:?}", out);
        prop_assert!(out.ends_with('\n') && !out[..out.len() - 1].ends_with('\n'), "{:?}", out);
        let rest = &out[body.len()..];
        if lines.is_empty() {
            prop_assert_eq!(rest, "\n");
        } else if body.is_empty() {
            prop_assert_eq!(rest, lines);
        } else {
            let sep = rest.strip_suffix(lines.as_str());
            prop_assert!(matches!(sep, Some("\n" | "\n\n")), "{:?}", out);
        }
    }

    // A blank message has no subject, so its trailers become the subject
    // paragraph, which is never read. `yonk save` rejects blank messages.
    #[test]
    fn blank_message_gets_only_the_trailers(m in blank(), t in trailers()) {
        let out = append(&m, &t);
        let lines = format_trailers(&t);
        prop_assert_eq!(&out, if lines.is_empty() { "\n" } else { &lines });
        prop_assert_eq!(parse(&out), Trailers::default());
    }

    #[test]
    fn subject_only_never_yields_trailers(
        m in assemble(yonk_block().prop_map(|b| vec![b])),
    ) {
        prop_assert_eq!(parse(&m), Trailers::default(), "{:?}", m);
    }

    #[test]
    fn only_the_last_paragraph_is_read(
        hidden in assemble((subject(), yonk_block(), last()).prop_map(|(s, y, l)| vec![s, y, l])),
        read in assemble((subject(), yonk_block()).prop_map(|(s, y)| vec![s, y])),
    ) {
        prop_assert_eq!(parse(&hidden), Trailers::default(), "{:?}", hidden);
        prop_assert_ne!(parse(&read), Trailers::default(), "{:?}", read);
    }

    #[test]
    fn intent_of_is_one_line(
        m in prop_oneof![
            message(),
            assemble((subject(), yonk_block()).prop_map(|(s, y)| vec![s, y])),
            blank(),
            garbage(),
        ],
    ) {
        check_intent(&m)?;
    }

    #[test]
    fn damaged_input_never_panics(
        m in message(),
        t in trailers(),
        junk in garbage(),
        at in any::<Index>(),
        cut in any::<Index>(),
    ) {
        let mut damaged = append(&m, &t);
        damaged.insert_str(boundary(&damaged, at), &junk);
        damaged.truncate(boundary(&damaged, cut));
        check_intent(&damaged)?;
        let read = parse(&damaged);
        let _ = format_trailers(&read);
        check_intent(&append(&damaged, &t))?;
        check_intent(&append(&damaged, &read))?;
    }
}
