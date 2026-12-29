# IPython import merge replay

Replayed Yonk `654b552` against IPython `65fa4887fa7ae76f87c958202f57b01d635aed61`.
To repeat with the debug binary while preserving the multi-repository results, run

```sh
cargo build -p yonk
bash bench/run.sh --only ipython/ipython --why --jobs 3 \
  --yonk "$PWD/target/debug/yonk" --out /tmp/ipython.json --markdown /tmp/ipython.md
```

| Sample | Git conflicts | Yonk conflicts | Resolved | Added |
| --- | ---: | ---: | ---: | ---: |
| Checked-in baseline, 300 merges | 11 | 10 | 1 | 0 |
| First 300 merges of replay | 11 | 9 | 2 | 0 |
| Full replay, 500 merges | 14 | 11 | 3 | 0 |

The raw replay commit order matched `git rev-list --merges --max-count=500`
at the pinned revision. All 500 merges ran. Comparing the first 300 with
`bench/results.json`, the only additional resolution was `79c9bc8`.
The seven unresolved Python files retained the same counts by filename.

## Review of all three resolutions

For each file, replayed `yonk merge` on the merge base and both parents
and diffed the complete output against the merge commit.

- `79c9bc8` · `IPython/core/tests/test_magic.py` · The human resolution
  imports both `sleep` and `Thread` twice. Yonk keeps each once and places
  them between the subprocess and textwrap imports. The rest of the file
  matches byte for byte. This explains the new `human_only_edit` candidate.
- `479eba0` · `IPython/core/history.py` · The existing content candidate
  remains. Yonk uses `dict[int, str]` where the human used
  `typing.Dict[int, str]` for `output_hist_reprs`.
- `8225d78` · `IPython/core/debugger.py` · Beyond the baseline window,
  Yonk omits one blank line before `RGX_EXTRA_INDENT`. Python ASTs match.

Review found no new false clean. The comparison covers conflict resolutions.
It does not establish runtime behavior of the entire IPython suite.
