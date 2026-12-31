//! What the tests that make random edits to real files share
//! (`far_apart_edits.rs`, `merge_laws.rs`): the fixture files, a seeded
//! generator and the edits of one line.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use yonk_core::Language;

/// One line of the base changed by one side. `new` replaces the line: empty
/// deletes it, and two lines copy it.
#[derive(Clone, PartialEq)]
pub struct Edit {
    pub ours: bool,
    pub line: usize,
    pub kind: &'static str,
    pub new: String,
}

/// splitmix64.
pub struct Rng(pub u64);

impl Rng {
    pub fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) % n as u64) as usize
    }
}

/// FNV-1a.
pub fn hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The first word of at least two letters at or after `from`.
fn word(line: &str, from: usize) -> Option<(usize, usize)> {
    let b = line.as_bytes();
    let mut i = from;
    while i < b.len() {
        let start = i;
        while i < b.len() && b[i].is_ascii_alphabetic() {
            i += 1;
        }
        if i - start >= 2 {
            return Some((start, i));
        }
        i += 1;
    }
    None
}

pub fn is_comment(line: &str) -> bool {
    let t = line.trim_start();
    ["//", "#", "/*", "* ", "<!--"]
        .iter()
        .any(|m| t.starts_with(m))
}

/// An edit of `line`, or `None` when this kind cannot apply to it.
pub fn edit(rng: &mut Rng, ours: bool, lines: &[&str], line: usize, kind: usize) -> Option<Edit> {
    let old = lines[line];
    let (kind, new) = match kind {
        0 => {
            let from = rng.below(old.len().max(1));
            let (_, end) = word(old, from).or_else(|| word(old, 0))?;
            let tail = if ours { "Ours" } else { "Theirs" };
            ("word", format!("{}{tail}{}", &old[..end], &old[end..]))
        }
        // A last line with no newline cannot be copied as it stands.
        1 => (
            "copy",
            format!("{old}{}", old.strip_suffix('\n').map(|_| old)?),
        ),
        2 => ("delete", String::new()),
        _ => {
            if !is_comment(old) {
                return None;
            }
            let body = old.trim_end_matches(['\r', '\n']);
            let at = body
                .strip_suffix("-->")
                .or_else(|| body.strip_suffix("*/"))
                .map_or(body.len(), str::len);
            let side = if ours { "ours" } else { "theirs" };
            (
                "comment",
                format!("{} ({side}) {}", old[..at].trim_end(), &old[at..]),
            )
        }
    };
    Some(Edit {
        ours,
        line,
        kind,
        new,
    })
}

pub struct Source {
    pub file: String,
    pub path: String,
    pub text: String,
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        // Saved differences from git: the cases, not files to edit.
        if path.ends_with("far_apart_p0") {
            continue;
        }
        if path.is_dir() {
            walk(&path, out);
        } else {
            out.push(path);
        }
    }
}

pub fn is_data(path: &str) -> bool {
    let ext = Path::new(path).extension().and_then(|e| e.to_str());
    matches!(
        ext,
        Some("md" | "markdown" | "mdx" | "yaml" | "yml" | "toml" | "json" | "lock")
    )
}

/// The fixture files to edit, one per distinct text and merge path.
pub fn sources() -> Vec<Source> {
    let root = super::test_support::manifest_dir().join("../../tests/fixtures");
    let mut files = Vec::new();
    walk(&root, &mut files);
    files.sort();
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for file in files {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        let stem = name.split('.').next().unwrap_or("");
        let version = matches!(stem, "base" | "ours" | "theirs" | "expected");
        let dir = file.parent().unwrap();
        let named = version
            .then(|| std::fs::read_to_string(dir.join("path")).ok())
            .flatten();
        let path = match named {
            Some(p) => p.trim().to_owned(),
            // The pre-commit cases hold their versions without a name.
            None if version && dir.parent().is_some_and(|d| d.ends_with("precommit")) => {
                ".pre-commit-config.yaml".to_owned()
            }
            None => name,
        };
        if Language::from_path(Path::new(&path)).is_none() && !is_data(&path) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        if seen.insert((path.clone(), text.clone())) {
            let file = file.strip_prefix(&root).unwrap();
            out.push(Source {
                file: file.to_string_lossy().into_owned(),
                path,
                text,
            });
        }
    }
    out
}
