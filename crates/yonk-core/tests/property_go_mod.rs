//! Check go.mod merges against independent three-way decisions per entry.
use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed},
};
use yonk_core::structured::{go_mod::merge, Structured};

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

type Versions = [Option<u8>; 3];

fn edits() -> impl Strategy<Value = Versions> {
    (0u8..4)
        .prop_flat_map(|base| {
            let side =
                prop_oneof![5 => Just(Some(base)), 1 => Just(None), 2 => (0u8..4).prop_map(Some)];
            (Just(Some(base)), side.clone(), side)
        })
        .prop_map(|(b, o, t)| [b, o, t])
}

fn rows() -> impl Strategy<Value = Vec<Versions>> {
    let add = prop::option::of(0u8..4);
    (
        prop::collection::vec(edits(), 1..9),
        prop::collection::vec((add.clone(), add.clone()), 0..6),
        add.clone(),
        add,
    )
        .prop_map(|(mut rows, shared, ours, theirs)| {
            rows.extend(shared.into_iter().map(|(o, t)| [None, o, t]));
            rows.push([None, ours, None]);
            rows.push([None, None, theirs]);
            rows
        })
}

#[derive(Default)]
struct File {
    go: u8,
    direct: Vec<String>,
    indirect: Vec<String>,
    replace: Vec<String>,
    exclude: Vec<String>,
}

impl File {
    fn render(&self, compact: bool) -> String {
        let mut s = format!("module example.com/app\n\ngo 1.{}\n", 20 + self.go);
        for (verb, lines) in [
            ("require", &self.direct),
            ("require", &self.indirect),
            ("replace", &self.replace),
            ("exclude", &self.exclude),
        ] {
            match lines.as_slice() {
                [] => (),
                [line] if compact => s.push_str(&format!("\n{verb} {line}\n")),
                _ => s.push_str(&format!("\n{verb} (\n\t{}\n)\n", lines.join("\n\t"))),
            }
        }
        s
    }
}

// Flatten blocks, retaining duplicate entries, versions and trailing comments.
fn entries(text: &str) -> Vec<String> {
    let mut block = None;
    let mut lines = Vec::new();
    for line in text.lines().map(str::trim).filter(|s| !s.is_empty()) {
        if line == ")" {
            assert!(block.take().is_some());
        } else if let Some(verb) = line.strip_suffix(" (") {
            assert!(block.replace(verb).is_none());
        } else if let Some(verb) = block {
            lines.push(format!("{verb} {line}"));
        } else {
            lines.push(line.to_owned());
        }
    }
    assert!(block.is_none());
    lines.sort();
    lines
}

// The fourth column is the expected merge. Absence participates in equality
// exactly like a version, so delete/change and divergent additions clash.
fn columns([b, o, t]: Versions, conflict: &mut bool) -> [Option<u8>; 4] {
    let merged = if o == t || t == b {
        o
    } else if o == b {
        t
    } else {
        *conflict = true;
        None
    };
    [b, o, t, merged]
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn never_loses_edits(req in rows(), rep in rows(), excl in rows(),
                         go in edits(), compact in any::<[bool;3]>()) {
        let mut files: [File; 4] = Default::default();
        let mut conflict = false;
        let go = go.map(|v| v.or(go[0]));
        for (file, v) in files.iter_mut().zip(columns(go, &mut conflict)) {
            file.go = v.unwrap_or_default();
        }
        for (id, row) in req.into_iter().enumerate() {
            for (file, v) in files.iter_mut().zip(columns(row, &mut conflict)) {
                if let Some(v) = v {
                    let line = format!("example.com/m{id} v1.{v}.0");
                    if id % 3 == 0 {
                        file.indirect.push(format!("{line} // indirect"));
                    } else {
                        file.direct.push(line);
                    }
                }
            }
        }
        for (id, row) in rep.into_iter().enumerate() {
            for (file, v) in files.iter_mut().zip(columns(row, &mut conflict)) {
                if let Some(v) = v {
                    file.replace
                        .push(format!("example.com/r{id} => ../r{id}-{v}"));
                }
            }
        }
        for (id, row) in excl.into_iter().enumerate() {
            // Exclusions have no editable value beyond the key.
            for (file, v) in files
                .iter_mut()
                .zip(columns(row.map(|v| v.map(|_| 0)), &mut conflict))
            {
                if v.is_some() {
                    file.exclude.push(format!("example.com/e{id} v1.0.0"));
                }
            }
        }
        let [base, ours, theirs, expected] = files;
        let (b, o, t) = (
            base.render(compact[0]),
            ours.render(compact[1]),
            theirs.render(compact[2]),
        );
        for x in [&o, &t] {
            for result in [merge(&b, x, &b), merge(&b, &b, x), merge(&b, x, x)] {
                prop_assert_eq!(result, Structured::Clean(x.clone()));
            }
        }
        let forward = merge(&b, &o, &t);
        let reverse = merge(&b, &t, &o);
        let context = format!("base\n{b}ours\n{o}theirs\n{t}");
        for (result, other) in [(&forward, &reverse), (&reverse, &forward)] {
            if let Structured::Clean(text) = result {
                prop_assert!(
                    !conflict && !other.is_conflict(),
                    "{}clean\n{}",
                    context,
                    text
                );
                prop_assert_eq!(
                    entries(text),
                    entries(&expected.render(false)),
                    "{}",
                    context
                );
            }
        }
    }

    #[test]
    fn divergent_changes(base in 0u8..4, delta in 1u8..4, compact in any::<[bool;3]>()) {
        for directive in ["require", "replace", "go"] {
            let [b, o, t] = std::array::from_fn(|i| {
                let v = (base + [0, delta, delta % 3 + 1][i]) % 4;
                let mut file = File::default();
                match directive {
                    "require" => file.direct.push(format!("example.com/m0 v1.{v}.0")),
                    "replace" => file.replace.push(format!("example.com/r0 => ../r0-{v}")),
                    _ => file.go = v,
                }
                file.render(compact[i])
            });
            for result in [merge(&b, &o, &t), merge(&b, &t, &o)] {
                prop_assert!(result.is_conflict(), "{}{}{} {:?}", b, o, t, result);
            }
        }
    }

    #[test]
    fn damaged_inputs(index in any::<usize>(), garbage in "[()\"\r/=>\\[,.\\]é✓\\t ]{1,40}", minor in 0u8..4) {
        let file = File {
            direct: vec![format!("example.com/m0 v1.{minor}.0")],
            replace: vec!["example.com/r0 => ../r0-0".into()],
            exclude: vec!["example.com/e0 v1.0.0".into()],
            ..File::default()
        };
        let b = file.render(false);
        let x = file.render(true).replace("go 1.20", "go 1.21");
        let lines: Vec<_> = b.lines().filter(|line| !line.is_empty()).collect();
        let line = lines[index % lines.len()];
        let duplicated = b.replacen(line, &format!("{line}\n{line}"), 1);
        let mut noisy = b.clone();
        noisy.insert_str(index % b.len(), &format!("\n{garbage}\n"));
        let cut = noisy
            .char_indices()
            .nth(index % noisy.chars().count())
            .unwrap()
            .0;
        for bad in [
            &b[..index % b.len()],
            &noisy,
            &noisy[..cut],
            &duplicated,
            b.trim_end(),
        ] {
            let _ = merge(bad, &b, &x);
            let _ = merge(&b, bad, &x);
            let _ = merge(&b, &x, bad);
        }
    }
}
