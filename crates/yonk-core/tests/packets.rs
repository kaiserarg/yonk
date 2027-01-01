//! Snapshot tests for conflict packets (bead yonk-dff.24).
//!
//! Each case merges the conflict inputs in `tests/snapshots/packets/<case>/`
//! and compares the packet's JSON with `tests/snapshots/packets/<case>.json`.
//! Run with `UPDATE_SNAPSHOTS=1` to rewrite the snapshots after an intended
//! change, and review the diff.

use std::path::{Path, PathBuf};

use yonk_core::merge::merge_files_report;
use yonk_core::packet::{self, Intent, PacketInput};
use yonk_core::{MergeOptions, MergeOutcome};

#[path = "../src/test_support.rs"]
mod test_support;

/// (fixture, file extension).
const CASES: &[(&str, &str)] = &[
    ("py_conflict_with_callers", "py"),
    ("ts_delete_vs_edit", "ts"),
    ("go_rename_vs_edit", "go"),
];

fn snapshots() -> PathBuf {
    test_support::manifest_dir().join("tests/snapshots/packets")
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

#[test]
fn packets_match_snapshots() {
    let update = std::env::var_os("UPDATE_SNAPSHOTS").is_some();
    let mut failed = Vec::new();
    for &(case, ext) in CASES {
        let dir = snapshots().join(case);
        let v = |stem: &str| read(&dir.join(format!("{stem}.{ext}")));
        let (base, ours, theirs) = (v("base"), v("ours"), v("theirs"));
        let path = format!("src/{case}.{ext}");
        let report = merge_files_report(
            Path::new(&path),
            &base,
            &ours,
            &theirs,
            &MergeOptions::default(),
        )
        .unwrap();
        let MergeOutcome::Conflict { merged, conflicts } = &report.outcome else {
            panic!("{case}: expected a conflict");
        };
        let input = PacketInput {
            path: &path,
            base: &base,
            ours: &ours,
            theirs: &theirs,
            merged,
            marker_size: 0,
        };
        let intent = Intent {
            ours: Some("ours: subject".into()),
            theirs: Some("theirs: subject".into()),
        };
        let p = packet::build(&input, intent);
        // Every conflict block is in the packet, on some entry.
        let blocks: usize = p.conflicts.iter().map(|c| c.lines.len()).sum();
        assert_eq!(blocks, *conflicts, "{case}");
        let got = packet::to_json(&p);
        let snap = snapshots().join(format!("{case}.json"));
        if update {
            std::fs::write(&snap, &got).unwrap();
        } else if !snap.exists() || read(&snap) != got {
            failed.push(format!(
                "{case}: packet differs from {}\n{got}",
                snap.display()
            ));
        }
    }
    assert!(
        failed.is_empty(),
        "{}\n(rerun with UPDATE_SNAPSHOTS=1 to accept)",
        failed.join("\n")
    );
}

/// Build the packet of one snapshot case, with intent.
fn case_packet(case: &str, ext: &str) -> packet::Packet {
    let dir = snapshots().join(case);
    let v = |stem: &str| read(&dir.join(format!("{stem}.{ext}")));
    let (base, ours, theirs) = (v("base"), v("ours"), v("theirs"));
    let path = format!("src/{case}.{ext}");
    let report = merge_files_report(
        Path::new(&path),
        &base,
        &ours,
        &theirs,
        &MergeOptions::default(),
    )
    .unwrap();
    let input = PacketInput {
        path: &path,
        base: &base,
        ours: &ours,
        theirs: &theirs,
        merged: report.outcome.text(),
        marker_size: 0,
    };
    packet::build(&input, Intent::default())
}

#[test]
fn max_bytes_drops_callers_first_and_stays_valid_json() {
    let full = case_packet("py_conflict_with_callers", "py");
    let callers: usize = full.conflicts.iter().map(|c| c.callers.len()).sum();
    assert!(callers >= 2, "fixture needs callers: {full:#?}");
    let findings = |p: &packet::Packet| {
        p.findings.len() + p.conflicts.iter().map(|c| c.findings.len()).sum::<usize>()
    };
    let full_size = packet::to_json(&full).len();
    // Shrink the budget a byte at a time: callers always go before findings,
    // and whenever the result fits, it fits as valid JSON.
    for budget in (0..=full_size).rev() {
        let mut p = full.clone();
        packet::trim(&mut p, budget);
        let json = packet::to_json(&p);
        let back: packet::Packet = serde_json::from_str(&json).expect("valid JSON");
        assert_eq!(back, p);
        if p.trimmed.findings > 0 {
            assert_eq!(
                p.trimmed.callers, callers,
                "findings dropped before callers"
            );
        }
        assert_eq!(findings(&p) + p.trimmed.findings, findings(&full));
        let left: usize = p.conflicts.iter().map(|c| c.callers.len()).sum();
        assert_eq!(left + p.trimmed.callers, callers);
        if p.trimmed.callers < callers || p.trimmed.findings < findings(&full) {
            assert!(json.len() <= budget, "{budget}: {} bytes", json.len());
        }
        // The texts to fix are never cut.
        for (a, b) in p.conflicts.iter().zip(&full.conflicts) {
            assert_eq!((&a.base, &a.ours, &a.theirs), (&b.base, &b.ours, &b.theirs));
        }
    }
}

#[test]
fn build_never_panics_on_odd_input() {
    let odd = [
        "",
        "<<<<<<<\n",
        "<<<<<<< ours\nx\n",
        "<<<<<<< ours\n|||||||\n=======\n>>>>>>>\n",
        "=======\n>>>>>>> theirs\n<<<<<<< ours\n",
        "def (\n<<<<<<< ours\n\u{0}\u{feff}é\n=======\n\r\n>>>>>>> theirs\n",
        "func {{{{\n<<<<<<< ours\n}\n=======\n{\n>>>>>>> theirs",
    ];
    for path in ["a.py", "a.ts", "a.go", "a.txt", ""] {
        for merged in odd {
            for side in odd {
                let input = PacketInput {
                    path,
                    base: side,
                    ours: merged,
                    theirs: side,
                    merged,
                    marker_size: 0,
                };
                let mut p = packet::build(&input, Intent::default());
                packet::trim(&mut p, 0);
                let _ = packet::to_json(&p);
            }
        }
    }
}

/// A finding's message shows the dots in the name of a type's member, which
/// its key writes `%2E`. Its symbol is the key: that ties it to the entity.
#[test]
fn a_finding_shows_the_dots_of_a_members_name() {
    for (member, key, shown) in [
        ("'x.y'", "D.x%2Ey", "D.x.y"),
        ("[A.b]", "D.[A%2Eb]", "D.[A.b]"),
        ("z", "D.z", "D.z"),
    ] {
        let text = |to: &str| format!("interface D {{\n  {member}: {to};\n  b: string;\n}}\n");
        let (base, ours, theirs) = (text("0"), text("1"), text("2"));
        let options = MergeOptions::default();
        let report =
            merge_files_report(Path::new("a.ts"), &base, &ours, &theirs, &options).unwrap();
        let MergeOutcome::Conflict { merged, .. } = &report.outcome else {
            panic!("{member}: expected a conflict");
        };
        let input = PacketInput {
            path: "a.ts",
            base: &base,
            ours: &ours,
            theirs: &theirs,
            merged,
            marker_size: 0,
        };
        let packet = packet::build(&input, Intent::default());
        let [conflict] = &packet.conflicts[..] else {
            panic!("{member}: {packet:?}");
        };
        assert_eq!(conflict.entity.as_deref(), Some(key));
        let [finding] = &conflict.findings[..] else {
            panic!("{member}: {packet:?}");
        };
        assert_eq!(finding.symbol, key);
        let start = format!("both sides edited `{shown}`;");
        assert!(finding.message.starts_with(&start), "{}", finding.message);
    }
}
