//! Python pins the merged files no longer agree on (bead yonk-q1v1, a
//! follow-up of yonk-d95h).
//!
//! git runs the merge driver once per file, so a pin bumped on both sides
//! can be taken at the higher version in `requirements*.txt` while
//! `pyproject.toml`, `package_constraints.txt` and `manifest.json` stay
//! conflicted and get resolved to the other side. home-assistant/core
//! #191783: zeroconf 0.152.0 against 0.153.0, and the resolved files
//! disagree.
//!
//! The rule reads exact pins (`name==version`) from the pin files of the
//! merge (by file name: `*requirements*.txt`, `*constraints*.txt` and `.in`
//! variants, `pyproject.toml`, `setup.cfg`, `manifest.json`). For a package
//! pinned once in each of at least two merged files, whose pinned versions
//! were equal in base, ours and theirs within the files that pinned it, a
//! merged result that no longer has one version is reported, one
//! [`FindingKind::PinMismatch`] per file with the package as the symbol.
//!
//! Files that still have conflict markers are left out (a human already has
//! to look), as are `>=`, `~=` and `===` specifiers, wildcard pins, and
//! names pinned twice in one file (markers). Pins that already differed in
//! base, ours or theirs are not reported: the merge did not cause them.

use super::{FileVersions, Finding, FindingKind, MergeSide, MAX_FILE_BYTES};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Package name (PEP 503 normalized) to its pinned version, or `None` when
/// the file pins it more than once, even to the same version.
type Pins = HashMap<String, Option<String>>;

fn is_pin_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    match name.as_str() {
        "pyproject.toml" | "setup.cfg" | "manifest.json" => true,
        _ => {
            (name.ends_with(".txt") || name.ends_with(".in"))
                && (name.contains("requirements") || name.contains("constraints"))
        }
    }
}

fn has_conflict_markers(text: &str) -> bool {
    text.lines()
        .any(|l| l.starts_with("<<<<<<<") || l.starts_with("=======") || l.starts_with(">>>>>>>"))
}

fn name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')
}

fn version_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'!' | b'+' | b'_' | b'-')
}

/// PEP 503: lowercase, each run of `-_.` becomes one `-`.
fn normalize(name: &[u8]) -> String {
    let mut out = String::with_capacity(name.len());
    let mut dash = false;
    for &b in name {
        if matches!(b, b'-' | b'_' | b'.') {
            dash = true;
        } else {
            if dash {
                out.push('-');
                dash = false;
            }
            out.push(b.to_ascii_lowercase() as char);
        }
    }
    if dash {
        out.push('-');
    }
    out
}

/// The exact pins (`name==version`) in `text`, in any of the pin files'
/// syntaxes.
fn pins(text: &str) -> Pins {
    let mut out = Pins::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").as_bytes();
        let mut i = 0;
        while i + 1 < line.len() {
            if &line[i..i + 2] != b"==" {
                i += 1;
                continue;
            }
            let start = i;
            i += 2;
            let prev = start.checked_sub(1).map(|p| line[p]);
            if matches!(prev, Some(b'=' | b'!' | b'<' | b'>' | b'~'))
                || line.get(start + 2) == Some(&b'=')
            {
                continue;
            }
            // Name: skip spaces and an `[extras]` block going back.
            let mut e = start;
            while e > 0 && line[e - 1] == b' ' {
                e -= 1;
            }
            if e > 0 && line[e - 1] == b']' {
                match line[..e].iter().rposition(|&b| b == b'[') {
                    Some(open) => e = open,
                    None => continue,
                }
            }
            let mut s = e;
            while s > 0 && name_byte(line[s - 1]) {
                s -= 1;
            }
            // Version.
            let mut v = start + 2;
            while v < line.len() && line[v] == b' ' {
                v += 1;
            }
            let mut w = v;
            while w < line.len() && version_byte(line[w]) {
                w += 1;
            }
            if s == e || v == w || line.get(w) == Some(&b'*') {
                continue;
            }
            let (Ok(version), name) = (std::str::from_utf8(&line[v..w]), normalize(&line[s..e]))
            else {
                continue;
            };
            let version = version.to_string();
            out.entry(name)
                .and_modify(|old| *old = None)
                .or_insert(Some(version));
            i = w;
        }
    }
    out
}

/// The one version of `name` pinned across `maps`, `Err` when they differ or
/// one pins it more than once, `Ok(None)` when none pins it; also the number
/// of pinning files.
fn agreed<'a>(maps: &[&'a Pins], name: &str) -> Result<(Option<&'a str>, usize), ()> {
    let mut value: Option<&str> = None;
    let mut n = 0;
    for m in maps {
        match m.get(name) {
            Some(Some(v)) => {
                n += 1;
                match value {
                    Some(old) if old != v => return Err(()),
                    _ => value = Some(v),
                }
            }
            Some(None) => return Err(()),
            None => {}
        }
    }
    Ok((value, n))
}

/// Push a [`FindingKind::PinMismatch`] onto `out` for each file whose pin
/// the merge left at a different version than the same package's pin in
/// another file.
pub(super) fn pin_mismatches(files: &[FileVersions], out: &mut Vec<Finding>) {
    let pin_files: Vec<&FileVersions> = files
        .iter()
        .filter(|f| {
            is_pin_file(f.path)
                && !f.merged.is_empty()
                && [f.base, f.ours, f.theirs, f.merged]
                    .iter()
                    .all(|t| t.len() <= MAX_FILE_BYTES)
                && !has_conflict_markers(f.merged)
        })
        .collect();
    if pin_files.len() < 2 {
        return;
    }
    // [base, ours, theirs, merged] pins per file.
    let all: Vec<[Pins; 4]> = pin_files
        .iter()
        .map(|f| [pins(f.base), pins(f.ours), pins(f.theirs), pins(f.merged)])
        .collect();
    let names: BTreeSet<&str> = all
        .iter()
        .flat_map(|p| p[3].iter())
        .filter(|(_, v)| v.is_some())
        .map(|(n, _)| n.as_str())
        .collect();
    for name in names {
        let group: Vec<usize> = (0..all.len())
            .filter(|&i| matches!(all[i][3].get(name), Some(Some(_))))
            .collect();
        if group.len() < 2 {
            continue;
        }
        let mut sides: [Option<&str>; 3] = [None; 3];
        let mut shared = false;
        let mut consistent = true;
        for (v, side) in sides.iter_mut().enumerate() {
            let maps: Vec<&Pins> = group.iter().map(|&i| &all[i][v]).collect();
            match agreed(&maps, name) {
                Ok((value, n)) => {
                    *side = value;
                    shared |= n >= 2;
                }
                Err(()) => consistent = false,
            }
        }
        if !consistent || !shared {
            continue;
        }
        let merged: Vec<&str> = group
            .iter()
            .filter_map(|&i| all[i][3].get(name)?.as_deref())
            .collect();
        if merged.iter().all(|v| *v == merged[0]) {
            continue;
        }
        for (k, &i) in group.iter().enumerate() {
            let mine = merged[k];
            let mut others: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
            for (j, &o) in group.iter().enumerate() {
                if merged[j] != mine {
                    others.entry(merged[j]).or_default().push(pin_files[o].path);
                }
            }
            let others: Vec<String> = others
                .iter()
                .map(|(v, paths)| format!("=={v} in {}", paths.join(", ")))
                .collect();
            let side = match (sides[1] == Some(mine), sides[2] == Some(mine)) {
                (true, false) => Some(MergeSide::Ours),
                (false, true) => Some(MergeSide::Theirs),
                _ => None,
            };
            out.push(Finding {
                path: Some(pin_files[i].path.to_string()),
                kind: FindingKind::PinMismatch,
                symbol: name.to_string(),
                side,
                message: format!(
                    "`{name}` is pinned =={mine} here but {}; base, ours and theirs kept them equal",
                    others.join("; ")
                ),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(text: &str, name: &str) -> Option<Option<String>> {
        pins(text).get(name).cloned()
    }

    #[test]
    fn scanner_table() {
        let some = |v: &str| Some(Some(v.to_string()));
        let cases: Vec<(&str, &str, Option<Option<String>>)> = vec![
            ("zeroconf==0.153.0\n", "zeroconf", some("0.153.0")),
            ("foo[bar]==1.0\n", "foo", some("1.0")),
            ("foo==1.0; python_version<\"3.9\"\n", "foo", some("1.0")),
            ("foo==1.0 # old\n", "foo", some("1.0")),
            ("# foo==1.0\n", "foo", None),
            ("foo===1.0\n", "foo", None),
            ("foo>=1.0\n", "foo", None),
            ("foo~=1.0\n", "foo", None),
            ("foo==1.*\n", "foo", None),
            ("foo == 1.0\n", "foo", some("1.0")),
            ("  \"zeroconf==0.153.0\",\n", "zeroconf", some("0.153.0")),
            (
                "\"requirements\": [\"zeroconf==0.153.0\"]\n",
                "zeroconf",
                some("0.153.0"),
            ),
            (
                "Py_SynologyDSM.api==1.0\n",
                "py-synologydsm-api",
                some("1.0"),
            ),
            ("naïve==1.0 é\n", "ve", some("1.0")),
            ("foo==1.0\nfoo==2.0\n", "foo", Some(None)),
            ("foo==1.0\nfoo==1.0\n", "foo", Some(None)),
            ("", "foo", None),
        ];
        for (text, name, want) in cases {
            assert_eq!(one(text, name), want, "{text:?}");
        }
    }

    const NAMES: [&str; 4] = [
        "requirements.txt",
        "pyproject.toml",
        "package_constraints.txt",
        "homeassistant/components/x/manifest.json",
    ];

    fn line(v: &str) -> String {
        format!("zeroconf=={v}\n")
    }

    /// `(base, ours, theirs, merged)` versions per file, `None` = file text.
    fn run(files: &[(&str, [&str; 4])]) -> Vec<Finding> {
        let texts: Vec<(&str, [String; 4])> = files
            .iter()
            .map(|(p, v)| {
                (
                    *p,
                    [0, 1, 2, 3].map(|i| {
                        if v[i].is_empty() || v[i].contains('\n') || v[i].starts_with('<') {
                            v[i].to_string()
                        } else {
                            line(v[i])
                        }
                    }),
                )
            })
            .collect();
        let fv: Vec<FileVersions> = texts
            .iter()
            .map(|(p, t)| FileVersions {
                path: p,
                base: &t[0],
                ours: &t[1],
                theirs: &t[2],
                merged: &t[3],
            })
            .collect();
        let mut out = Vec::new();
        pin_mismatches(&fv, &mut out);
        out.sort();
        out
    }

    #[test]
    fn home_assistant_case() {
        let taken = |i: usize| if i == 0 { "0.153.0" } else { "0.152.0" };
        let files: Vec<(&str, [&str; 4])> = NAMES
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let m = if i == 0 { "0.153.0" } else { taken(1) };
                (*p, ["0.150.0", "0.152.0", "0.153.0", m])
            })
            .collect();
        let found = run(&files);
        assert_eq!(found.len(), 4, "{found:?}");
        for f in &found {
            assert_eq!(f.kind, FindingKind::PinMismatch);
            assert_eq!(f.symbol, "zeroconf");
            let want = if f.path.as_deref() == Some("requirements.txt") {
                MergeSide::Theirs
            } else {
                MergeSide::Ours
            };
            assert_eq!(f.side, Some(want), "{f:?}");
        }
        assert!(found[0].message.contains("pinned =="));
    }

    fn two<'a>(a: [&'a str; 4], c: [&'a str; 4]) -> Vec<(&'static str, [&'a str; 4])> {
        vec![(NAMES[0], a), (NAMES[1], c)]
    }

    #[test]
    fn silent_cases() {
        let b = "0.150.0";
        let all_theirs = [b, "0.152.0", "0.153.0", "0.153.0"];
        let mixed = [b, "0.152.0", "0.153.0", "0.152.0"];
        // All files take the same side.
        assert!(run(&two(all_theirs, all_theirs)).is_empty());
        // Disagreed in base.
        let t = [b, "0.152.0", "0.153.0", "0.153.0"];
        let t2 = ["0.140.0", "0.140.0", "0.140.0", "0.152.0"];
        assert!(run(&two(t, t2)).is_empty());
        // A file still has conflict markers.
        let conflicted = [b, "0.152.0", "0.153.0", "<<<<<<< ours\nzeroconf==1\n"];
        assert!(run(&two(all_theirs, conflicted)).is_empty());
        // Pinned only once.
        let none = [b, "", "", ""];
        assert!(run(&two(all_theirs, none)).is_empty());
        // Duplicate pin in one file.
        let dup = [
            "zeroconf==1\nzeroconf==2\n",
            "zeroconf==1\nzeroconf==2\n",
            "zeroconf==1\nzeroconf==2\n",
            "zeroconf==1\nzeroconf==2\n",
        ];
        assert!(run(&two(mixed, dup)).is_empty());
        // Only one pin file.
        assert!(run(&[(NAMES[0], mixed)]).is_empty());
        // Not a pin file.
        assert!(run(&[(NAMES[0], mixed), ("notes.txt", all_theirs)]).is_empty());
        // `>=` is no exact pin.
        let ge = [
            "zeroconf>=1\n",
            "zeroconf>=2\n",
            "zeroconf>=3\n",
            "zeroconf>=2\n",
        ];
        assert!(run(&two(mixed, ge)).is_empty());
        // A file added on one side only.
        let added = ["", "", "0.153.0", "0.153.0"];
        let other = [b, b, b, b];
        assert!(run(&two(added, other)).is_empty());
    }

    #[test]
    fn pinned_twice_is_silent() {
        let other = ["1", "2", "3", "3"];
        let twice = "zeroconf==2\nzeroconf==2\n";
        let cases = [
            ["zeroconf==1\nzeroconf==2\n", "2", "3", "2"],
            ["1", twice, "3", twice],
            // Shrunk by tests/property_py_pins.rs.
            ["zeroconf==1\nzeroconf==1\n", "2", "3", "2"],
            ["1", "2", "zeroconf==3\nzeroconf==3\n", "2"],
        ];
        for case in cases {
            assert!(run(&two(case, other)).is_empty(), "{case:?}");
        }
        // The same files without the second pin are reported.
        assert_eq!(run(&two(["1", "2", "3", "2"], other)).len(), 2);
    }
}
