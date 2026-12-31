Open: clean merges whose text differs from `git merge-file`'s, found by
`crates/yonk-core/tests/far_apart_edits.rs` with `YONK_FAR_APART=50`.
`<name>.git.<ext>` is git's text. The fixture corpus does not run these (no
`base.<ext>` here). When one merges as git does, move it to a fixture
directory of its own.

- `json_renamed_key_moved`: each side renames a top-level key; Yonk moves one.
- `py_deleted_blank_line_kept`: ours deletes a blank line, theirs the class
  line; Yonk keeps the blank line. The same happens in TypeScript, JavaScript
  and C#.
