//! Compare JSONC merges with independent three-way decisions on JSON values.
use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed},
};
use serde_json::{json, Value};
use yonk_core::structured::{self, Format, Structured};

fn merge(b: &str, o: &str, t: &str) -> Structured {
    structured::merge(Format::JsonConfig, b, o, t)
}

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

#[derive(Debug, Clone)]
struct Entry {
    style: u8,
    versions: [Option<u8>; 3],
    children: Option<Vec<Entry>>,
}

fn entries() -> impl Strategy<Value = Vec<Entry>> {
    let leaf = (any::<u8>(), 0u8..12).prop_map(|(style, edit)| Entry {
        style,
        children: None,
        versions: match edit {
            0 => [None, Some(1), None],
            1 => [None, None, Some(2)],
            2 => [None, Some(1), Some(2)],
            3 => [None, Some(1), Some(1)],
            4 => [Some(0), None, Some(0)],
            5 => [Some(0), Some(1), None],
            6 => [Some(0), Some(1), Some(2)],
            7 => [Some(0), Some(1), Some(1)],
            8 => [Some(0), Some(1), Some(0)],
            9 => [Some(0), Some(0), Some(2)],
            _ => [Some(0); 3],
        },
    });
    prop::collection::vec(
        leaf.prop_recursive(2, 20, 3, |inner| {
            (any::<u8>(), 0..8, prop::collection::vec(inner, 1..5)).prop_map(
                |(style, delete, children)| Entry {
                    style,
                    children: Some(children),
                    versions: [
                        Some(0),
                        (delete != 1).then_some(0),
                        (delete != 2).then_some(0),
                    ],
                },
            )
        }),
        1..6,
    )
}

// The path identifies an entry even when earlier siblings disappear.
fn object(entries: &[Entry], path: &str, side: usize) -> Value {
    Value::Object(
        entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| {
                let v = e.versions[side]?;
                let key = format!("{path}_{i}");
                let value = match &e.children {
                    Some(children) => object(children, &key, side),
                    None if e.style & 8 != 0 => json!([key, [v]]),
                    None => json!(format!("{key}_v{v}")),
                };
                Some((key, value))
            })
            .collect(),
    )
}

// Absence is a version too. Only objects present in all three recurse.
fn resolve(b: Option<&Value>, o: Option<&Value>, t: Option<&Value>) -> Result<Option<Value>, ()> {
    if o == t || t == b {
        return Ok(o.cloned());
    }
    if o == b {
        return Ok(t.cloned());
    }
    let (Some(Value::Object(b)), Some(Value::Object(o)), Some(Value::Object(t))) = (b, o, t) else {
        return Err(());
    };
    let mut result = serde_json::Map::new();
    for key in o.keys().chain(t.keys()) {
        if let Some(v) = resolve(b.get(key), o.get(key), t.get(key))? {
            result.insert(key.clone(), v);
        }
    }
    Ok(Some(Value::Object(result)))
}

fn render(entries: &[Entry], value: &Value, path: &str, trailing: bool) -> String {
    let mut s = String::from("{\n");
    let mut left = value.as_object().unwrap().len();
    for (i, e) in entries.iter().enumerate() {
        let key = format!("{path}_{i}");
        let Some(v) = value.get(&key) else { continue };
        left -= 1;
        let decoration = e.style % 5;
        match decoration {
            1 => s.push_str(&format!("// c{key}\n")),
            2 => s.push_str(&format!("/* c{key} */\n")),
            _ => {}
        }
        s.push_str(&format!("\"{key}\": "));
        if let Some(children) = &e.children {
            s.push_str(&render(children, v, &key, e.style & 16 != 0));
        } else if v.is_array() && e.style & 32 != 0 {
            s.push_str(&format!("[{},[{},],]", v[0], v[1][0]));
        } else {
            s.push_str(&v.to_string())
        }
        if left > 0 || trailing {
            s.push(',')
        }
        match decoration {
            3 => s.push_str(&format!(" // t{key}")),
            4 => s.push_str(&format!(" /* t{key} */")),
            _ => {}
        }
        s.push('\n');
    }
    s + &format!("// end{path}\n}}")
}

fn file(entries: &[Entry], v: &Value, trailing: bool, crlf: bool) -> String {
    let s = format!("// header\n{}\n", render(entries, v, "k", trailing));
    if crlf {
        s.replace('\n', "\r\n")
    } else {
        s
    }
}

// Generated strings contain no slashes or whitespace. Keep comment multiplicity.
fn read(s: &str) -> (Value, Vec<&str>) {
    let mut comments = vec![];
    let mut json = String::new();
    for line in s.lines() {
        let (code, comment) = line.split_at(line.find('/').unwrap_or(line.len()));
        if !comment.is_empty() {
            comments.push(comment.trim())
        }
        for c in code.chars().filter(|c| !c.is_ascii_whitespace()) {
            if matches!(c, ']' | '}') && json.ends_with(',') {
                json.pop();
            }
            json.push(c);
        }
    }
    comments.sort_unstable();
    (serde_json::from_str(&json).unwrap(), comments)
}

proptest! {
    #![proptest_config(config())]
    #[test]
    fn one_side_or_identical(rows in entries(), comma in any::<bool>(), crlf in any::<bool>()) {
        let [b, o, t] = [0, 1, 2].map(|i| file(&rows, &object(&rows, "k", i), comma, crlf));
        for x in [&o, &t] {
            for result in [merge(&b, x, &b), merge(&b, &b, x), merge(&b, x, x)] {
                prop_assert_eq!(result, Structured::Clean(x.clone()));
            }
        }
    }

    #[test]
    fn never_loses_edits(rows in entries(), comma in any::<bool>(), crlf in any::<bool>()) {
        let values = [0, 1, 2].map(|i| object(&rows, "k", i));
        let [b, o, t] = values.each_ref().map(|v| file(&rows, v, comma, crlf));
        let expected = resolve(Some(&values[0]), Some(&values[1]), Some(&values[2]));
        let forward = merge(&b, &o, &t);
        let reverse = merge(&b, &t, &o);
        for (result, other) in [(&forward, &reverse), (&reverse, &forward)] {
            if let Structured::Clean(s) = result {
                prop_assert!(!other.is_conflict());
                let Ok(Some(v)) = &expected else {
                    return Err(TestCaseError::fail(format!("false clean: {s}")));
                };
                let wanted = file(&rows, v, comma, crlf);
                let (actual, comments) = read(s);
                prop_assert_eq!(&actual, v);
                prop_assert_eq!(comments, read(&wanted).1);
            }
        }
    }

    #[test]
    fn damaged_inputs(rows in entries(), index in any::<usize>(), garbage in r#"[{}\[\],:"/*\r\n\t é✓]{1,40}"#) {
        let [b, o, t] = [0, 1, 2].map(|i| file(&rows, &object(&rows, "k", i), true, false));
        let at = index % b.len(); // ASCII by construction
        let mut inserted = b.clone();
        inserted.insert_str(at, &garbage);
        let mut duplicated = b.clone();
        let start = b[..at].rfind('\n').map_or(0, |i| i + 1);
        let end = at + b[at..].find('\n').unwrap() + 1;
        duplicated.insert_str(start, &b[start..end]);
        let deep = format!(
            "// header\n{}0\n{}",
            "{\n\"a\": ".repeat(200),
            "}\n".repeat(200)
        );
        for bad in [
            &b[..at],
            &inserted,
            &duplicated,
            b.trim_end(),
            &deep,
            &format!("{b}/*"),
        ] {
            let _ = merge(bad, &o, &t);
            let _ = merge(&b, bad, &t);
            let _ = merge(&b, &o, bad);
        }
    }
}

#[test]
fn divergent_changes() {
    for style in 0..5 {
        for comma in [false, true] {
            for depth in [0, 2] {
                for base in [Some(0), None] {
                    for theirs in [Some(2), None] {
                        if base == theirs {
                            continue;
                        }
                        let mut rows = vec![Entry {
                            style,
                            versions: [base, Some(1), theirs],
                            children: None,
                        }];
                        for _ in 0..depth {
                            rows = vec![Entry {
                                style: if comma { 16 } else { 0 },
                                versions: [Some(0); 3],
                                children: Some(rows),
                            }];
                        }
                        let [b, o, t] =
                            [0, 1, 2].map(|i| file(&rows, &object(&rows, "k", i), comma, false));
                        assert!(merge(&b, &o, &t).is_conflict());
                        assert!(merge(&b, &t, &o).is_conflict());
                    }
                }
            }
        }
    }
}
