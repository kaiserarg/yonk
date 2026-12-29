//! One side of a merge holds every change of the other and more (bead
//! yonk-cw5k9.46). The merge driver sees three files and no history, so it
//! can't tell whether the shorter side removed the extra lines on purpose: the
//! file stays a conflict there, in both side orders. The answer from branch
//! history is `absorbed::longer_side`, tested next to it on real merges.

use std::process::Command;

const BASE: &str = "\
export interface ShareMenuProps {
  url: string
  title?: string
}

export function ShareMenu({
  url,
  title,
}: ShareMenuProps) {
  return <Menu url={url} title={title} />
}
";

/// `BASE` with these lines after its `title` prop and its `title` argument.
fn with(props: &str, args: &str) -> String {
    BASE.replace("  title?: string\n", &format!("  title?: string\n{props}"))
        .replace("  title,\n", &format!("  title,\n{args}"))
}

/// Merges `long` and `short` with the driver in both side orders.
fn stays_a_conflict(tag: &str, base: &str, short: &str, long: &str) {
    let dir = std::env::temp_dir().join(format!("yonk-longer-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (ours, theirs) in [(long, short), (short, long)] {
        for (name, text) in [("base", base), ("ours", ours), ("theirs", theirs)] {
            std::fs::write(dir.join(name), text).unwrap();
        }
        let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
            .current_dir(&dir)
            .args(["merge", "base", "ours", "theirs", "src/ShareMenu.tsx"])
            .output()
            .unwrap();
        let merged = std::fs::read_to_string(dir.join("ours")).unwrap();
        assert_eq!(out.status.code(), Some(1), "{tag}: {out:?}\n{merged}");
        assert!(merged.contains("<<<<<<<"), "{tag}: {merged}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_merge_driver_leaves_the_longer_side_a_conflict() {
    let short = with(
        "  copyLabel?: string\n  extraItems?: ReactNode\n",
        "  copyLabel = 'Copy',\n  extraItems,\n",
    );
    let long = with(
        "  copyLabel?: string\n  showMail?: boolean\n  extraItems?: ReactNode\n",
        "  copyLabel = 'Copy',\n  showMail = false,\n  extraItems,\n",
    );
    stays_a_conflict("driver", BASE, &short, &long);
}

/// The longer side also puts a tag around the line that both sides added.
#[test]
fn the_merge_driver_leaves_a_wrapped_line_a_conflict() {
    let menu = |items: &str| format!("export const menu = (\n  <Menu>\n    <Copy />\n{items}  </Menu>\n)\n");
    let short = menu("    {extraItems}\n");
    let long = menu("    <Show when={showMail}>\n    {extraItems}\n    </Show>\n");
    stays_a_conflict("wrapped", &menu(""), &short, &long);
}
