//! Key-level three-way merges against an independent map oracle and Git.
use proptest::prelude::*;
use proptest::test_runner::RngSeed;
use std::{collections::BTreeMap, fs, path::Path, process::Command};
use yonk_core::{merge_files, MergeOptions, MergeOutcome};

type Map = BTreeMap<String, u8>;

fn render(path: &str, map: &Map) -> String {
    if path == "config.json" {
        return serde_json::to_string_pretty(map).unwrap() + "\n";
    }
    let (header, sep) = if path == "config.toml" {
        ("[settings]\n", " = ")
    } else if path == ".env.example" {
        ("", "=")
    } else {
        ("", ": ")
    };
    let mut out = header.to_owned();
    for (key, value) in map {
        out.push_str(&format!("{key}{sep}{value}\n"));
    }
    out
}

// Parse only the generated subset (bare keys and decimal integers). Reject
// duplicate keys even if both copies would yield the same map entry.
fn parse(path: &str, text: &str) -> Map {
    if path == "config.json" {
        let map: Map = serde_json::from_str(text).unwrap();
        assert_eq!(text.matches(':').count(), map.len());
        return map;
    }
    let mut lines = text.lines();
    let sep = if path == "config.toml" {
        assert_eq!(lines.next(), Some("[settings]"));
        " = "
    } else if path == ".env.example" {
        "="
    } else {
        ": "
    };
    let mut map = Map::new();
    for line in lines {
        let (key, value) = line.split_once(sep).unwrap();
        assert!(map.insert(key.into(), value.parse().unwrap()).is_none());
    }
    map
}

fn git_clean(base: &str, ours: &str, theirs: &str) -> bool {
    let dir = std::env::temp_dir().join(format!("yonk-structured-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    for (name, text) in [("base", base), ("ours", ours), ("theirs", theirs)] {
        fs::write(dir.join(name), text).unwrap();
    }
    let output = Command::new("git")
        .current_dir(&dir)
        .args(["merge-file", "-p", "ours", "base", "theirs"])
        .output()
        .unwrap();
    fs::remove_dir_all(dir).unwrap();
    match output.status.code() {
        Some(0) => true,
        Some(1..=127) => false,
        _ => panic!("git merge-file failed: {output:?}"),
    }
}

fn edit(old: Option<u8>, op: u8) -> Option<u8> {
    match op {
        0 => old,
        1 => None,
        n => Some(n),
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 96,
        rng_seed: RngSeed::Fixed(0x995),
        ..ProptestConfig::default()
    })]

    #[test]
    fn never_worse_than_git(rows in prop::collection::vec(
        (prop::option::of(2u8..10), 0u8..10, 0u8..10, any::<bool>()), 2..10
    )) {
        // Exercise both scenarios on every draw. Keep one stable entry so
        // deleting all mutable keys still leaves a YAML mapping.
        for overlap in [false, true] {
            let mut maps = [(); 4].map(|_| Map::from([("k0_separator".into(), 1)]));
            for (i, &(old, a, b, left)) in rows.iter().enumerate() {
                let (ours, theirs) = match (overlap, i) {
                    (true, 0) if old.is_some() && a < 4 => (None, Some(11)),
                    (true, 0) => (Some(10), Some(11)),

                    (false, 0) => (Some(10), old),
                    (false, 1) => (old, Some(11)),
                    (_, _) if left => (edit(old, a), old),
                    _ => (old, edit(old, b)),
                };
                let expected = if ours == old { theirs } else { ours };
                for (map, value) in maps.iter_mut().zip([old, ours, theirs, expected]) {
                    if let Some(v) = value {
                        map.insert(format!("k{i}"), v);
                    }
                }
            }
            for path in [
                "config.json", "compose.yaml", "config.toml", "list.txt",
                "schema.prisma", "config.yml", "config.yaml", ".env.example",
            ] {
                let [base, ours, theirs] = std::array::from_fn(|i| render(path, &maps[i]));
                let result = merge_files(Path::new(path), &base, &ours, &theirs, &MergeOptions::default()).unwrap();
                let must_merge = !overlap && git_clean(&base, &ours, &theirs);
                match result {
                    MergeOutcome::Clean(text) => {
                        prop_assert!(!overlap, "{} falsely clean: {}", path, text);
                        prop_assert_eq!(parse(path, &text), maps[3].clone(), "{}", path);
                    }
                    MergeOutcome::Conflict { .. } if !overlap => {
                        prop_assert!(!must_merge, "{} worse than Git", path);
                    }
                    _ => {}
                }
            }
        }
    }
}
