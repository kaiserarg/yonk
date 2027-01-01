# C# merges of five projects, replayed

C# support is built but off in what we ship. This run asks whether it can go on. **It can't
yet:** 10 of the 94 conflicts that Yonk removed are wrong merges (9 of them in one merge, from
one cause), and git leaves a conflict in all 10. `yonk check` raised no false alarm.

A [later run](../20270101T021500Z-csharp-replay/README.md) found an 11th wrong merge among the 90 read as right here.

| | |
|---|--:|
| Merges | 772 |
| Files both sides changed | 2082 |
| Conflicts with git | 445 |
| of which Yonk merges clean | 94 |
| Clean with both, other text | 6 |
| Yonk conflicts, git doesn't | 9 |
| Read by hand | 100 |
| of which wrong | 10 |

All 100 files were read, not a sample. 52 of them are byte for byte what the project committed.

## The merges

`bench/csharp.toml` lists them: the newest merges of dotnet/efcore (77), jellyfin/jellyfin (197),
AvaloniaUI/Avalonia (179), ppy/osu (215) and dotnet/roslyn (104), taken on December 31, 2026 until
about 400 `.cs` files per repo had changed on both sides. Its comments name the commit each
repo was read from. Left out: merges with more than one merge base (43) and files that a side
deleted. Renamed files are only in the whole-merge numbers below.

## By tool

`files.tsv` has one row per file: 1 is a conflict, 0 a clean merge. Each file was merged alone.

| Repo | Files | Git conflicts | Yonk removed / added | Mergiraf removed / added | Weave removed / added |
|---|--:|--:|--:|--:|--:|
| dotnet/efcore | 401 | 149 | 44 / 7 | 31 / 7 | 51 / 10 |
| jellyfin/jellyfin | 410 | 43 | 9 / 1 | 12 / 11 | 9 / 0 |
| AvaloniaUI/Avalonia | 466 | 78 | 10 / 0 | 41 / 4 | 24 / 2 |
| ppy/osu | 405 | 80 | 19 / 1 | 26 / 9 | 11 / 2 |
| dotnet/roslyn | 400 | 95 | 12 / 0 | 48 / 7 | 28 / 3 |
| Total | 2082 | 445 | 94 / 9 | 158 / 38 | 123 / 17 |

Only Yonk's clean merges were read. How many of the conflicts that Mergiraf and Weave removed are
right is not known, so the table does not say which tool is better.

`bench.tsv` has the same counts for whole merges with `yonk bench`, where git runs the tool as its
merge driver and follows renames (`bench/` has the files behind it). Yonk removes 87 conflicts
there, not 94: seven files keep git's conflict because their new code uses a name that is in conflict in another file.
Weave and Mergiraf were not run that way on dotnet/efcore: it took too long.

## Wrong clean merges

`read.tsv` has the verdict on each file.

1. **dotnet/efcore c9bfc1dc5983, 9 files.** One side renamed test methods and the properties they
   use (`RequiredRelated` to `RequiredAssociate`). The other side added tests under the old names.
   Yonk keeps the added tests as they are. `AssociationsProjectionTestBase.cs` then uses a
   property that is gone and does not compile. The other 8 files override those tests, or a
   renamed one, and most expect SQL with the old names. As a merge driver, Yonk keeps git's conflict in 4
   of the 9 and merges 5 clean with a warning that names the conflict elsewhere.
2. **dotnet/roslyn c40ba18afebd, `CompletionListMergerTest.cs`.** Both sides renamed one test,
   each to another name, and rewrote it. Yonk keeps both copies. They assert opposite results for
   the same call, so one must fail.

The same small cases in Java give the same result, and the second in TypeScript too: neither is a fault of the
C# pack alone.

## Clean with both, other text

Yonk is right in all 6. Git defines a method, field or property twice in 5 of them. In the
sixth only the order differs.

## Yonk conflicts, git doesn't

- 7 files in dotnet/efcore (2568c371858a, e5080b768cc0): needless. A side adds a method inside
  `#if` that shares a long line with another method.
- `ItemCountService.cs` in jellyfin b3713b370f80: one side edits a method body that the other
  replaced and moved. Git's result is what the project committed.
- `TestSceneTabletSettings.cs` in osu 973c4c831979: a good catch. Git's result, which the project
  committed, defines two properties twice.
- In the whole merges also `PlayerPanelOverlay.cs` in osu 9860bba2f3fc: needless. One side renames
  a class, the other edits it.

## `yonk check`

448 findings in the 772 merges (`findings.tsv`), none a false alarm:

- 3 broken references (jellyfin e1af8dce0589, Avalonia 80f3fadac4fa): one side deleted a method,
  the other added a call. Both projects committed the broken code.
- 2 duplicate definitions (efcore 46a6dca7e82d, 4068e2451306): both sides added one method. Git
  and Yonk merge both files clean. Yonk's result is wrong there too, but it says so.
- 443 notes that both sides edited one member. A script compared the named member in base, ours
  and theirs and confirmed 364. The other 79 were looked up in the diffs (most are one merge that edits
  the attribute on one side and the body on the other): all true.

It does not report the 10 wrong merges above.

## Time

CPU seconds of `yonk merge`, the middle of 5 runs. Each side adds one line to the file. Other work
ran on the machine, so take them as rough.

| C# file | KB | s | Java file | KB | s |
|---|--:|--:|---|--:|--:|
| `DocumentFormattingTest.cs` | 629 | 0.3 | `FormatterBugsTests.java` | 396 | 0.6 |
| `Binder_Expressions.cs` | 605 | 2.8 | `Parser.java` | 530 | 0.9 |
| `NullableWalker.cs` | 696 | 2.3 | `ASTConverter15Test.java` | 543 | 1.0 |
| `CommandLineTests.cs` | 834 | 4.5 | `FormatterRegressionTests.java` | 911 | 1.2 |
| `BoundNodes.xml.Generated.cs` | 1005 | 3.3 | | | |

A large C# file takes about three times as long as a Java file of its size. The C# files are from
dotnet/roslyn, the Java files from eclipse-jdt/eclipse.jdt.core (its default branch that day).
Over the 2082 real files the middle is 0.12 s and 95% take under 1 s. The slowest
is a 407 KB test file in roslyn 03c868624654: 15 s.

As git's merge driver, Yonk took about two minutes for each of three files in efcore
46a6dca7e82d, a merge that changes many files. Without git the same files take under a second.

## Commands

Yonk was built from the source of that day with `cargo build --release -p yonk --features csharp`.
Mergiraf is 0.20.0 and Weave 0.7.1 (`bench/tools.sh`).

```bash
bench/run.sh --config bench/csharp.toml --yonk YONK --tools git,yonk,weave,mergiraf --why --jobs 2 --work WORK
R=bench/runs/20261231T030000Z-csharp-replay/replay.py
python3 -I $R files --work WORK/repos --yonk YONK --mergiraf MERGIRAF --weave WEAVE_DRIVER > files.tsv
python3 -I $R check --work WORK/repos --yonk YONK > findings.tsv
```

`replay.py` puts the versions and results of each file in `WORK/repos/out`, for reading them. Nothing here
was compiled or tested: "right" and "wrong" are readings of the text. The folder holds names,
commits and numbers only, no source.
