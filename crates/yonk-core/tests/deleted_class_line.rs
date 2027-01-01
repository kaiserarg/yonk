//! One side deletes the `class X:` line, which makes its methods functions,
//! and the other side deletes one of the methods. The result must not hold
//! that method outside a conflict, and it must be the same in every run: the
//! method's body can hold a line that looks like its header (`get` calls
//! `self.session.get(path)`), and which of the two passed for the header once
//! hung on the order of a hash map.

use std::path::Path;

use yonk_core::{merge_files, MergeOptions, MergeOutcome};

const HEADER: &str = "class Client:\n";

/// Methods, each with the line that must not come back once it is deleted.
const METHODS: &[(&str, &str)] = &[
    (
        "    def __init__(self, session):\n        self.session = session\n",
        "self.session = session",
    ),
    (
        "    async def get(self, path):\n        return await self.session.get(path)\n",
        "self.session.get(path)",
    ),
    (
        "    def close(self):\n        self.session.close()\n        self.pool.close()\n",
        "self.pool.close()",
    ),
    (
        "    def put(self, path, body):\n        url = self.url(path)\n        return self.session.put(url, body)\n",
        "self.session.put(url, body)",
    ),
    (
        "    async def post(self, path):\n        return await self.session.post(path)\n",
        "self.session.post(path)",
    ),
];

fn merge(base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    let path = Path::new("client.py");
    merge_files(path, base, ours, theirs, &MergeOptions::default()).unwrap()
}

/// The class, or its methods alone, without method `out`.
fn file(header: &str, out: Option<usize>) -> String {
    let methods: Vec<&str> = METHODS
        .iter()
        .enumerate()
        .filter(|(i, _)| Some(*i) != out)
        .map(|(_, (text, _))| *text)
        .collect();
    format!("{header}{}", methods.join("\n"))
}

#[test]
fn a_deleted_method_never_comes_back_clean() {
    let base = file(HEADER, None);
    let no_class = file("", None);
    for (i, (_, line)) in METHODS.iter().enumerate() {
        let no_method = file(HEADER, Some(i));
        for (ours, theirs) in [(&no_method, &no_class), (&no_class, &no_method)] {
            let first = merge(&base, ours, theirs);
            if let MergeOutcome::Clean(text) = &first {
                assert!(!text.contains(line), "{line} is back:\n{text}");
            }
            // Each merge has hash maps with an order of their own.
            for _ in 0..40 {
                assert_eq!(merge(&base, ours, theirs), first, "{line}");
            }
        }
    }
}

/// The merge of the ticket: `get` stays a conflict, whichever side deletes it.
#[test]
fn a_method_with_a_line_like_its_header_conflicts() {
    let methods = [METHODS[0].0, METHODS[1].0, METHODS[4].0];
    let all = methods.join("\n");
    let base = format!("{HEADER}{all}");
    let no_get = format!("{HEADER}{}\n{}", methods[0], methods[2]);
    for (ours, theirs) in [(&no_get, &all), (&all, &no_get)] {
        for _ in 0..40 {
            let MergeOutcome::Conflict { merged, conflicts } = merge(&base, ours, theirs) else {
                panic!("clean");
            };
            assert_eq!(conflicts, 1, "{merged}");
            let start = merged.find("<<<<<<<").unwrap();
            let end = merged.find(">>>>>>>").unwrap();
            let get = merged.find("self.session.get(path)").unwrap();
            assert!((start..end).contains(&get), "{merged}");
        }
    }
}
