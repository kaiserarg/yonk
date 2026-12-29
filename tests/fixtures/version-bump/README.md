# Version constant bumped on both sides (bead yonk-slg.64)

The biggest fixable sub-pattern of the `same_entity_both_sides` bucket the
20-repo `yonk bench --why` run left (docs/BENCHMARK.md, 2026-12-14) that one
merge rule settles: a module's own version string bumped differently on
both sides, usually a release branch merged back into `main`. The human
merge kept the higher version every time, the rule the structured drivers
already apply to manifests (`crates/yonk-core/src/structured/bump.rs`).
The merge rule is `crates/yonk-core/src/merge/version.rs`.

Real cases (pallets/flask, `src/flask/__init__.py`, whole files; `expected`
is the merge commit's own file, which equals ours):

- `flask_153433f`: 2.3.3.dev -> ours 3.0.0.dev, theirs 2.3.3 (153433f, Merge remote-tracking branch 'origin/2.3.x')
- `flask_73739a2`: 2.2.3 -> ours 2.3.0.dev, theirs 2.2.4 (73739a2, Merge branch '2.2.x')
- `flask_97c8301`: 2.2.4 -> ours 2.3.2, theirs 2.2.5 (97c8301, Merge branch '2.2.x' into 2.3.x)
- `flask_ed5b240`: 2.2.3.dev -> ours 2.3.0.dev, theirs 2.2.3 (ed5b240, Merge branch '2.2.x')

Synthetic, for the other languages: `js_exports_version` (express-style
`exports.version`, semver), `go_version_const` (Go `const Version`, tags).

Every case is a release branch merged forward: one side stays on base's
release line (a patch, or a pre-release finalized), the other is on a newer
line. Only that shape merges.

Guards that must stay conflicts: `guard_downgrade` (one side lowers the
version), `guard_not_a_version_name` (`API_VERSION`),
`guard_comment_also_edited` (a side changed another line of the unit), and
`guard_both_new_lines` (1.0.0 to 1.1.0 against 2.0.0: both sides opened a new
release line, two competing release decisions, not a merge-forward).

## A version split over constants (bead yonk-d95h)

`split_parts_ha_191783`, from home-assistant/core #191783 (`homeassistant/const.py`,
trimmed): theirs (dev) bumps `MINOR_VERSION` 11 to 12, ours (release) bumps
`PATCH_VERSION` "0.dev0" to "1". Each constant changed on one side only, and
Yonk used to merge them cleanly into `2026.12.1`, a version neither side has.
The parts now conflict (`crates/yonk-core/src/merge/version_parts.rs`).
`guard_split_parts_one_side`: one side bumps all the parts it bumps and the
other side edits the line next to them; that still merges cleanly.

The Go fixtures cover prefixed names in a const group (`split_parts_go_const`)
and bare names (`split_parts_go_bare`). Bare names require two distinct parts
among major, minor, patch and micro. In `guard_go_bare_one_side` only one
side changes the version, so the adjacent timeout edit merges cleanly.
The structured fixtures cover JSON objects and TOML tables or dotted keys.

In `split_parts_separated` and its Go and TypeScript variants, the unchanged
minor line lets Git combine 2.0.0 and 1.0.1 into 2.0.1. Yonk conflicts on
both changed parts. In `guard_split_parts_comment_only`, the edit below
major changes only a comment and merges cleanly with the patch bump.
