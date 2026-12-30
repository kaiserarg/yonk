# Saved agent-PR runs, replayed with the duplicate-definition rule

The commit that added the rule (`merge/doubled_definitions.rs`) turns a line-merged result
that defines a class, function or method twice, because both sides added it, into a conflict.
Here every file both sides changed, in every entry of the saved runs, was merged with Yonk
built just before that commit and at it (`build.json`), including the files git merges
cleanly. The entries are those of `bench/runs/agent-prs-19-full-*/corpus.toml` and
`bench/runs/20261225T164533Z-agent-prs-19-repos/corpus.toml`: the landed merges and the
pairs of agent pull requests of all 19 repos.

| | |
|---|--:|
| Repos | 19 |
| Entries | 1354 |
| Entries not replayed | 0 |
| Files merged | 2965 |
| of which `git merge-file` merges cleanly | 2483 |
| Newly in conflict | 1 |
| of which correct clean merges before | 0 |
| Newly clean | 0 |
| Other changes of output | 0 |
| Crashes and timeouts, either binary | 0 |

No repo was left out. Since no file is newly clean and no other output changed, the rule adds
no wrong clean merge here.

## The newly conflicting file

BerriAI/litellm, pair `906ed3cad5cf` (#40009, #40047), `tests/e2e/proxy_client.py`. Git and
Yonk before the rule both merge it cleanly. Read by hand: that result was **wrong**. It
defines `Converged`, `NotConverged`, `await_converged`, `await_converged_everywhere` and
`ProxyClient.read_back_everywhere` twice each, one version from each side, with different
signatures. The later definition wins, so one side's `read_back_everywhere` calls an
`await_converged_everywhere` that takes other arguments. With the rule it is a conflict. The
conflict is coarse: its single hunk runs over most of the file.

So no correct clean merge was lost on these entries. This says nothing about how often the
rule would refuse a correct merge elsewhere: it changed one file of 2965.

## What is counted

- A file counts when git would hand it to a merge driver: both sides changed its content, or
  both added it. Renames are followed.
- Left out: 974 files with the same content on both sides, 14 deleted on a side (this covers
  every file the saved runs list as conflicted that is not here) and 3 whose content only one
  side changed.
- Each file is merged alone by `yonk merge`, against the recorded merge base. `.gitattributes`
  and cross-file `yonk check` findings play no part. The rule is in the file merge only.
- "Correct" is a reading of the text. No project was built or tested.

`files.tsv` has one row per file: the verdict of `git merge-file` and of both binaries, and
whether both printed the same result with the same verdict. `summary.json` has the counts per
repo.

## Commands

`before` and `after` are the two commits of `build.json`. Build each in its own target
directory, or cargo can take the first binary for the second.

```bash
python3 -I bench/runs/20261230T034400Z-dup-defs-replay/replay.py \
  --work WORK --before YONK_BEFORE --after YONK_AFTER
```

It fetches only the listed commits (depth 1) and the changed files, about 1.6 GB in all.
