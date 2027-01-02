# C# merges of five projects, replayed again

The first replay ([20261231T030000Z](../20261231T030000Z-csharp-replay/README.md)) left C# off:
10 merges that Yonk made clean were read as wrong. This run repeats it on the same merges after the fixes.
**C# still can't go on:** 2 clean merges are wrong, and git leaves a conflict in both.

A [later run](../20270101T095000Z-csharp-replay/README.md), after both were fixed, found 3 more wrong merges
among those read as right here.

| | First run | This run |
|---|--:|--:|
| Merges | 772 | 772 |
| Files both sides changed | 2082 | 2082 |
| Conflicts with git | 445 | 445 |
| of which Yonk merges clean | 94 | 84 |
| Clean with both, other text | 6 | 5 |
| Yonk conflicts, git doesn't | 9 | 14 |
| Clean merges with a verdict | 100 | 89 |
| of which wrong | 11 | 2 |

The first run reported 10 wrong merges. It was 11: `AdHocJsonQueryRelationalTestBase.cs` in
dotnet/efcore b6afc5172726 was read as right, but its added test calls two methods that the other
side had renamed. The project repaired it two days later. Yonk now leaves that conflict.

## Still wrong

Both files are in dotnet/efcore c9bfc1dc5983, with one cause. One side renamed test methods of a base
class and their overrides. The other added an override under an old name. Yonk keeps the added
override, and the base class has no such method any more, so it does not compile.

- `OwnedNavigationsProjectionTestBase.cs`: as git's merge driver, Yonk keeps git's conflict.
- `ComplexJsonBulkUpdateSqlServerTest.cs`: clean as a merge driver too. Yonk prints a warning that
  names the conflict in the file of the base class.

A small Java example with the same shape is also merged clean, so it is not a fault of the C# pack alone.

## What changed

`changed.tsv` has the 16 files with another result, all read by hand:

- 9 wrong merges are conflicts now.
- 4 new conflicts are good catches, where git is clean and its result is broken. In 2 of them a method is
  there twice, and Yonk makes the whole file (over 4,000 lines) one conflict, which is hard to work with.
- 2 new conflicts are needless, both on a `using` that one side removed.
- 1 clean merge now has the order that git and the project have.

To find them, the first run's source was built again. It gave the same counts as that run, and the
text of Yonk's result differs in these 16 files only. So the other 87 verdicts in `read.tsv` are
the first run's. They were not read again in full: a script looked in each for names in one side's new
code that the other side had dropped from the file, and found only standard .NET names.

Two replays of this run gave the same bytes for every file.

## Not repeated

- `yonk check` on all merges: it was stopped after 20 minutes with few merges done. On efcore c9bfc1dc5983 a build
  from a few hours before reported 9 files in conflict and no finding.
- Mergiraf, Weave and the whole merges with `yonk bench`. Their columns in `files.tsv` are empty.

## Commands

Yonk was built from the source of January 1, 2027 with `cargo build --release -p yonk --features csharp`.
REPOS holds a bare clone of each repo, named as in `replay.py`.

```bash
R=bench/runs/20261231T030000Z-csharp-replay/replay.py
YONK_PARSE_CLOCK=0 python3 -I $R files --jobs 4 --work REPOS --yonk YONK > files.tsv
```

Nothing here was compiled or tested: "right" and "wrong" are readings of the text. The folder holds names,
commits and numbers only, no source.
