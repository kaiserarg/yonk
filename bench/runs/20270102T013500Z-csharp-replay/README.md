# C# merges of five projects, replayed a fourth time

The [third replay](../20270101T095000Z-csharp-replay/README.md) left C# off: 3 clean merges were wrong.
This run repeats it on the same merges after three fixes. Two of the three are conflicts now.
**C# stays off:** the third is still merged clean, and git leaves a conflict there.

A [later run](../20270102T073500Z-csharp-replay/README.md), after that was fixed, switched C# on.

| | First run | Second run | Third run | This run |
|---|--:|--:|--:|--:|
| Merges | 772 | 772 | 772 | 772 |
| Files both sides changed | 2082 | 2082 | 2082 | 2082 |
| Conflicts with git | 445 | 445 | 445 | 445 |
| of which Yonk merges clean | 94 | 84 | 82 | 80 |
| Clean with both, other text | 6 | 5 | 5 | 5 |
| Yonk conflicts, git doesn't | 9 | 14 | 14 | 7 |
| Clean merges with a verdict | 100 | 89 | 87 | 85 |
| of which wrong | 11 | 2 | 3 | 1 |

## The three wrong merges of the third run

- AvaloniaUI/Avalonia 3ec3c0efd623, `VirtualizingStackPanelTests.cs`: fixed. The only conflict is the added test, which
  calls a method the way it was before the other side made it generic.
- dotnet/roslyn c702796f664d, `RazorBenchmarks.cs`: fixed. The only conflict is the added benchmark, which has the old
  path.
- dotnet/efcore b6afc5172726, `AdHocJsonQuerySqlServerTestBase.cs`: **still wrong**, with the same text as before. One
  side renamed the class `TestEnvironment`, in another file. The other added a test that uses the old name. It does not
  compile. The fix taught `yonk check` to report it, and it does (`broken-reference`, line 1003). But `yonk merge`
  calls the file clean. In a real `git merge` with Yonk as its driver the file is clean too, and the one warning about
  it is about a method in conflict in another file, not this name. 10 other files of that merge conflict.

## What changed

The third run's source was built again and gave that run's `files.tsv` byte for byte. Yonk's text differs between the
two builds in 10 files. In all 10, what each side changed and where the
result differs from the project's commit were read by hand, the largest edit (1,910 lines) only by its signatures and
conditions.

- The 2 fixed files above.
- 7 files of dotnet/efcore (2568c371858a and e5080b768cc0) that conflicted only with Yonk. One side adds tests, all or one
  of them in an `#if`, and the other edits other members. They are clean now, with git's text. All 7 are right; 1 is
  doubtful (`changed.tsv`).
- `Binder_Invocation.cs` of dotnet/roslyn be1f70f33d08 is in conflict as before. The conflict had a whole method in
  it and is now the few lines that git shows.

Two replays of this build gave the same bytes for every file.

## What this does not show

- The other 84 clean merges have the same text as in the third run and were not read again. `read.tsv` holds
  the verdicts of that run, whose README says how they were reached. 4 of them are doubtful.
- Nothing was compiled or tested: "right" and "wrong" are readings of the text.
- `yonk check` ran on the efcore b6afc5172726 merge only. Mergiraf and Weave were not run again.

## Commands

Yonk was built with `cargo build --release -p yonk` from main at d4f1359 with C# switched on by default. On main of that day, where it
was off, add `--features csharp`. REPOS holds a bare clone of each repo, named as in `replay.py`.

```bash
R=bench/runs/20261231T030000Z-csharp-replay/replay.py
YONK_PARSE_CLOCK=0 python3 -I $R files --jobs 4 --work REPOS --yonk YONK > files.tsv
```

The folder holds names, commits and numbers only, no source.
