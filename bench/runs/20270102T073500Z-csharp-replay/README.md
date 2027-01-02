# C# merges of five projects, replayed a fifth time

The [fourth replay](../20270102T013500Z-csharp-replay/README.md) left C# off: 1 clean merge was wrong, where git conflicts.
This run repeats it on the same merges after the fix (`checks/renamed_type_csharp.rs`). The fix needs the other files of
the merge, so this run also makes every merge for real, with `git merge` and Yonk as its driver.
**There, no clean merge is known to be wrong where git conflicts, so C# is on in what we ship.**

## The merges made by git, with Yonk as its driver

Of the 2082 files that both sides changed (`driver.tsv`):

| | Files |
|---|--:|
| Git conflicts, Yonk merges clean | 78 |
| Both conflict | 367 |
| Git merges clean, Yonk conflicts | 7 |
| Both merge clean | 1630 |

Every file that merges clean has the same text as in the replay by file below. Two files are clean there and in
conflict here. Both were read by hand:

- dotnet/efcore b6afc5172726, `AdHocJsonQuerySqlServerTestBase.cs`: **the wrong merge of the fourth run, fixed.** Ours adds
  a test that uses the class `TestEnvironment`, which theirs renamed in another file. Yonk keeps git's conflict around
  that test and names the class and its new names.
- dotnet/efcore 46a6dca7e82d, `AdHocMiscellaneousQueryRelationalTestBase.cs`: needless. The clean text is right, and the
  project committed it. Yonk keeps git's conflict because a method of the new test's name conflicts in another file.

## The files merged one by one

`yonk merge` gets three loose files here and can't see the rest of the merge, as in the runs before.

| | First run | Second run | Third run | Fourth run | This run |
|---|--:|--:|--:|--:|--:|
| Merges | 772 | 772 | 772 | 772 | 772 |
| Files both sides changed | 2082 | 2082 | 2082 | 2082 | 2082 |
| Conflicts with git | 445 | 445 | 445 | 445 | 445 |
| of which Yonk merges clean | 94 | 84 | 82 | 80 | 80 |
| Clean with both, other text | 6 | 5 | 5 | 5 | 5 |
| Yonk conflicts, git doesn't | 9 | 14 | 14 | 7 | 7 |
| Clean merges with a verdict | 100 | 89 | 87 | 85 | 85 |
| of which wrong | 11 | 2 | 3 | 1 | 1 |

**The 1 wrong file is the one above.** Without the other files Yonk still merges it clean. With `--json` the report says that
the check `renamed-type` did not run.

The fourth run's source was built again. Its `files.tsv` is the same byte for byte, and so is Yonk's text for every
file, conflicts included. So `changed.tsv` is empty, and `read.tsv` holds the verdicts of the fourth run.

## What else was looked at

- In 30 of the merges git leaves a conflict and Yonk none, so nobody would look again. In those, the 15 files whose text
  differs from the project's commit were read a second time, by what each side changed. All are right. Of the others
  only the lines that differ from git's were read.
- `yonk check` ran on the 61 merges with a clean file to read. In those files it reports only the wrong merge above, and
  notes that both sides edited one member.
- It also reports a variable defined twice in `RelationalModel.cs` of dotnet/efcore 80af57a84a53. Git merges that file
  clean to the same text, and the project committed it.

## What this does not show

- The other verdicts were not checked again. 4 of them are doubtful. In one of these, ppy/osu d8f3dbf9885a, the file is
  right, but a test that only ours changed still makes a record the way it was before theirs added a parameter. Git merges
  that test clean too, and `yonk check` does not report it. 5 other files of that merge conflict.
- Nothing was compiled or tested: "right" and "wrong" are readings of the text.
- Files that a side renamed are not in the list.
- The driver takes time in a merge that changes many files: 39 s for the whole of efcore 46a6dca7e82d, where git alone
  takes 0.5 s, while other work ran on the machine.

## Commands

Yonk was built from main at 475602e with `cargo build --release -p yonk --features csharp`. Since this run C# is on without
the option. REPOS holds a bare clone of each repo, named as in `replay.py`.

```bash
R=bench/runs/20261231T030000Z-csharp-replay/replay.py
YONK_PARSE_CLOCK=0 python3 -I $R files --jobs 4 --work REPOS --yonk YONK > files.tsv
YONK_PARSE_CLOCK=0 python3 -I $R driver --jobs 4 --work REPOS --yonk YONK > driver.tsv
```

The folder holds names, commits and numbers only, no source.
