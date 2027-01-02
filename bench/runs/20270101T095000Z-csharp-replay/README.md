# C# merges of five projects, replayed a third time

The [second replay](../20270101T021500Z-csharp-replay/README.md) left C# off: 2 clean merges were wrong.
This run repeats it on the same merges after the fix (`merge/renamed_override.rs`).
Both are conflicts now. But a second reading of the clean merges found 3 others that are wrong, and git leaves a
conflict in all 3. **So C# can't go on yet.**

A [later run](../20270102T013500Z-csharp-replay/README.md), after three fixes, has 1 of the 3 left.

| | First run | Second run | This run |
|---|--:|--:|--:|
| Merges | 772 | 772 | 772 |
| Files both sides changed | 2082 | 2082 | 2082 |
| Conflicts with git | 445 | 445 | 445 |
| of which Yonk merges clean | 94 | 84 | 82 |
| Clean with both, other text | 6 | 5 | 5 |
| Yonk conflicts, git doesn't | 9 | 14 | 14 |
| Clean merges with a verdict | 100 | 89 | 87 |
| of which wrong | 11 | 2 | 3 |

## Wrong clean merges

None is new: the two runs before had the same text and called it right. In each, one side changed something
and every use of it, and the other side added a new use of the old form.

- AvaloniaUI/Avalonia 3ec3c0efd623, `VirtualizingStackPanelTests.cs`: one side made a method generic, the other
  added a call that names no type. It does not compile. The whole merge is clean with Yonk as git's driver, with no
  warning, and `yonk check` finds nothing. Java code with a changed parameter list is merged clean too.
- dotnet/efcore b6afc5172726, `AdHocJsonQuerySqlServerTestBase.cs`: one side renamed the class `TestEnvironment`, in
  another file. The other added a test that uses the old name. It does not compile.
- dotnet/roslyn c702796f664d, `RazorBenchmarks.cs`: one side changed how a method compares paths, and the argument in
  every call. The other added a call with the old argument. It compiles, but that benchmark throws.

The projects committed all three as they are here (the second byte for byte, the others but for white space) and
repaired them within two days. So "the same as the project's commit" does not prove that a merge is right.

## How the clean merges were read again

On January 1, 2027 the replay was run again and gave this `files.tsv` byte for byte.

- All 36 files with `as_committed` 0 were read: what each side changed, and where the result differs from the commit.
  In 17 of them it differs only in the order of members or in white space.
- The other 51 are the project's text byte for byte, by script.
- Scripts looked at all 87 for names that one side had removed from the whole repo or from the file's own
  project, for new calls to a method whose declaration the other side had changed, and for commits that touched
  the file in the four days after the merge. The hits, and the commits that read like a repair,
  were looked up by hand.

Four files are doubtful and stay "right" (notes in `read.tsv`). In 4 others the project's own commit is broken and Yonk's
text is right: efcore 0895e669b137, 63f2f8ea4f1e and 55e609c1d583, and roslyn e54a51f60922, which has conflict markers in it.

## What changed

Two files, the two that were wrong (`changed.tsv`), both in dotnet/efcore c9bfc1dc5983. Both were read
by hand. Each now has one conflict, around the override that one side added under a name that the other
side had renamed. Everything else in them merges as before. Git itself, with Yonk as its merge driver,
leaves both files in conflict too.

The second run's source was built again and replayed. It gave that run's `files.tsv` byte for byte, and
Yonk's text differs between the two builds in these 2 files only. Two replays of this run gave the same
bytes for every file.

## What this does not show

- The 51 files that are byte for byte what the project committed were not read in full, only checked by script (above).
- Nothing was compiled or tested: "right" and "wrong" are readings of the text.
- The 14 new conflicts where git is clean are those of the second run: some good catches, some needless.
- `yonk check`, Mergiraf, Weave and the whole merges with `yonk bench` were not run again (`yonk check` only
  on the Avalonia merge above).

## Commands

Yonk was built from commit ae9cbeb with `cargo build --release -p yonk --features csharp`. The second reading used a build of the
branch with C# on, without the option. REPOS holds a bare clone of each repo, named as in `replay.py`.

```bash
R=bench/runs/20261231T030000Z-csharp-replay/replay.py
YONK_PARSE_CLOCK=0 python3 -I $R files --jobs 4 --work REPOS --yonk YONK > files.tsv
```

The folder holds names, commits and numbers only, no source.
