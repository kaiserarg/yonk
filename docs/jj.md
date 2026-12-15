# Using Yonk with Jujutsu (jj)

Git calls Yonk automatically once `yonk setup` registers it as a merge driver.
Jujutsu doesn't use git merge drivers, so register Yonk as a jj merge tool
instead. Run `yonk setup --jj` inside a jj repo to write it to the repo's jj
config (add `--global` for your user config; `--uninstall` removes it,
`--dry-run` only prints), or add this to your jj config by hand
(`jj config edit --user`):

```toml
[merge-tools.yonk]
program = "yonk"
merge-args = ["merge", "--output", "$output", "--marker-size", "$marker_length", "--", "$base", "$left", "$right", "$path"]
merge-conflict-exit-codes = [1]
merge-tool-edits-conflict-markers = true
```

Then resolve conflicted files with:

```bash
jj resolve --tool yonk            # or set ui.merge-editor = "yonk"
```

How it works: jj has no in-place file like git's `%A`. With `--output`, `yonk merge`
reads `$left` without touching it and writes the merged file to `$output`;
`$path` gives Yonk the file's language. No shell wrapper is involved, so the
same config works on Linux, macOS and Windows. Yonk exits 1 when conflicts
remain; `merge-conflict-exit-codes` tells jj to keep the conflict markers Yonk
wrote instead of failing. With `--output`, conflicts default to diff3 style
(`|||||||` base section), the only git-style markers jj can parse; pass
`--conflict-style` to override. `--marker-size $marker_length` makes Yonk's
markers as long as jj expects: when a file already contains lines that look
like conflict markers (say a `=======` underline), jj uses longer markers and
would not recognise 7-character ones. If you set Yonk up for jj before this
argument was added, rerun `yonk setup --jj` (or update the pasted snippet).

`yonk setup` prints the same snippet. Keep this file and `JJ_SNIPPET` in
`crates/yonk/src/setup.rs` in sync (a test checks it).
