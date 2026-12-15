# Examples: merges where Git conflicts and Yonk is clean

Each folder holds one small, true merge: a `base` version and the `ours` and
`theirs` edits two agents made to it in parallel. Git's line merge conflicts on
every one of them; Yonk merges each one cleanly because it merges entity by
entity (function, method, class) instead of line by line, and merges
manifests such as `package.json` and `requirements/*.txt` key by key.

| Example | What the two agents did |
| --- | --- |
| [dependency-bumps](dependency-bumps/README.md) | bump the same dependencies in `package.json` and `requirements/dev.txt` |
| [typescript-class-methods](typescript-class-methods/README.md) | add different methods to one class |
| [python-adjacent-functions](python-adjacent-functions/README.md) | add functions next to each other, plus imports |
| [go-move-and-edit](go-move-and-edit/README.md) | one moves a function, the other edits it |

Run them all (needs `git` and a `yonk` on `PATH`, a `cargo build -p yonk`, or
`YONK=/path/to/yonk`):

```bash
bash examples/run.sh
```

Expected output:

```text
example                       git conflicts  yonk conflicts
dependency-bumps                          2               0
go-move-and-edit                          1               0
python-adjacent-functions                 1               0
typescript-class-methods                  1               0
```

An example with several files (`dependency-bumps`) keeps them as
`base/<path>`, `ours/<path>` and `theirs/<path>`, with Yonk's result in
`expected/<path>`; its row adds up the conflicts of all its files.

`crates/yonk/tests/examples.rs` runs every example with git and with the built
`yonk` in CI, so this output stays true.
