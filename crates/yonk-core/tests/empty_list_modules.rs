//! The modules for Go struct lists, `wire.NewSet` and TypeScript string
//! unions (bead yonk-cw5k9.66) leave a conflict they decline byte for byte as
//! it was. Both sides change the same entry here, which no rule may solve.

use std::path::Path;

use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

#[test]
fn a_declined_conflict_stays_byte_for_byte() {
    // (path, before the changed line, base's, ours' and theirs' line, after it)
    let cases = [
        (
            "rules.go",
            "package p\n\ntype Rule struct {\n\tName string\n\tMax  int\n}\n\nvar rules = []Rule{\n\t{Name: \"a\", Max: 1},\n",
            "\t{Name: \"b\", Max: 2},\n",
            "\t{Name: \"b\", Max: 3},\n",
            "\t{Name: \"b\", Max: 4},\n",
            "\t{Name: \"c\", Max: 5},\n}\n",
        ),
        (
            "wire.go",
            "package p\n\nimport \"github.com/google/wire\"\n\nvar Set = wire.NewSet(\n\tNewStore,\n",
            "\twire.Value(1),\n",
            "\twire.Value(2),\n",
            "\twire.Value(3),\n",
            "\tNewServer,\n)\n",
        ),
        (
            "mode.ts",
            "export type Mode =\n  | 'fast'\n",
            "  | 'slow';\n",
            "  | number;\n",
            "  | boolean;\n",
            "",
        ),
    ];
    for (path, before, base, one, other, after) in cases {
        let file = |line: &str| format!("{before}{line}{after}");
        for (ours, theirs) in [(one, other), (other, one)] {
            let got = merge_files(
                Path::new(path),
                &file(base),
                &file(ours),
                &file(theirs),
                &MergeOptions::default(),
            )
            .unwrap();
            let want = MergeOutcome::Conflict {
                merged: file(&format!(
                    "<<<<<<< ours\n{ours}=======\n{theirs}>>>>>>> theirs\n"
                )),
                conflicts: 1,
            };
            assert_eq!(got, want, "{path}");
        }
    }
}
