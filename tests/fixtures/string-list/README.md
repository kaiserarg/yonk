# Items inserted into a list inside one string, on both sides (bead yonk-bfca)

Follow-up of yonk-slg.64 (`same_entity_both_sides` bucket of the 20-repo
`yonk bench --why` run): prometheus' `--enable-feature` help text lists every
feature flag in one string, and two branches that each add a flag conflict
on that line, in the line merge and in the token merge (a string is one
token). The merge rule is
`crates/yonk-core/src/merge/same_statement/string_list.rs`.

Real cases (prometheus/prometheus, `cmd/prometheus/main.go`, whole files;
`expected` is the merge commit's own file, every other change of the file
merges as git merges it):

- `prometheus_170b889`: ours adds `metadata-default-time-range`, theirs adds
  `metadata-relabeling` at the same place and `promql-unquoted-utf8-names`
  elsewhere. The list is sorted, so the same-place items go in sorted order
  (170b889, Merge remote-tracking branch 'upstream/main' into
  metadata-default-time-range).
- `prometheus_85782d1`: ours adds `metadata-default-time-range`, theirs adds
  `auto-recording-metadata` at the head of the list (85782d1, the same
  branch merged again).

Synthetic: `py_argparse_choices_help` (Python, two places).

Guards that must stay conflicts: `guard_unsorted_same_place` (both sides
insert at one place in an unsorted list: the order is unknown) and
`guard_item_removed` (a side removed an item: not an insertion).
