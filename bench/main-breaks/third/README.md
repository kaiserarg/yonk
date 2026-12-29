# Does `yonk check` flag the merges that broke main? The third sample

Checks have since been written for the misses of the [first](../README.md) and the
[second sample](../second/README.md), so their scores no longer say how many new breaks
Yonk would catch. This is the same measurement on ten other public repos that no check
was written from. The three samples are kept apart and never added together.

**Result: it flags 1 of 5 real breaks, and wrongly fails 3 of 200 ordinary
merges.** In 2 more breaks yonk leaves the breaking file in conflict where git
merges it cleanly. Of the 2 it misses, 0 look catchable.

**Five breaks are too few for a rate.** The goal was 30. All six rounds of the stop rule
gave 5, with every repair commit of the ten repos read. With 1 of 5, the true share could
be anywhere from about 4% to 62% (95% interval). The 3 of 200 is the firmer number.

This is a fair test only until checks are built from its misses, or its false alarms are
repaired. After that it shows, like the other two, that the listed cases were fixed.
**That has now happened:** the sample was used to fix three checks, the false alarms about
[two Go `var` blocks](#duplicate-definition-two-var----blocks-in-one-go-package) (bead
`yonk-1lp83.409`), [a deleted Go name](#broken-reference-a-deleted-go-name-counts-for-typescript)
(bead `yonk-1lp83.410`) and [a field of a test's own table](#broken-reference-a-field-of-a-tests-own-table)
(bead `yonk-1lp83.411`), so it is no longer a fair score. The result above and the tables
below show the run before all three fixes.

Run with yonk 0.0.1, commit `2f5a90bf4e018ad05d7191e4a5245ffadae8ba27`.

<!-- tables:start (report.py writes this part) -->

## 1. Real breaks: how many `yonk check` flags

| Repo | Real breaks | Flagged | Conflict in that file | Missed | Error | Share flagged |
|---|--:|--:|--:|--:|--:|--:|
| payloadcms/payload | 0 | 0 | 0 | 0 | 0 | 0/0 |
| novuhq/novu | 1 | 1 | 0 | 0 | 0 | 1/1 (100%) |
| directus/directus | 0 | 0 | 0 | 0 | 0 | 0/0 |
| RocketChat/Rocket.Chat | 0 | 0 | 0 | 0 | 0 | 0/0 |
| pandas-dev/pandas | 1 | 0 | 0 | 1 | 0 | 0/1 (0%) |
| pydantic/pydantic-ai | 1 | 0 | 0 | 1 | 0 | 0/1 (0%) |
| langchain-ai/langchain | 0 | 0 | 0 | 0 | 0 | 0/0 |
| hashicorp/nomad | 0 | 0 | 0 | 0 | 0 | 0/0 |
| vitessio/vitess | 1 | 0 | 1 | 0 | 0 | 0/1 (0%) |
| DataDog/datadog-agent | 1 | 0 | 1 | 0 | 0 | 0/1 (0%) |
| **All** | 5 | 1 | 2 | 2 | 0 | **1/5 (20%)** |

Counting also the 4 breaks where the second half is only a lint rule, a dependency list or a generated file: 1/9 (11%) flagged (2 conflict, 6 missed, 0 error).

## 2. Ordinary merges: how often it cries wolf

| Repo | Merges | Error | Merges that fail the check | Findings that fail it | Of those wrong | Merges failed wrongly | `both-edited` notes |
|---|--:|--:|--:|--:|--:|--:|--:|
| payloadcms/payload | 20 | 0 | 1 | 2 | 2 | 1 | 44 |
| novuhq/novu | 20 | 0 | 1 | 24 | 24 | 1 | 9 |
| directus/directus | 20 | 0 | 0 | 0 | 0 | 0 | 0 |
| RocketChat/Rocket.Chat | 20 | 0 | 0 | 0 | 0 | 0 | 0 |
| pandas-dev/pandas | 20 | 0 | 0 | 0 | 0 | 0 | 0 |
| pydantic/pydantic-ai | 20 | 0 | 0 | 0 | 0 | 0 | 1 |
| langchain-ai/langchain | 20 | 0 | 0 | 0 | 0 | 0 | 0 |
| hashicorp/nomad | 20 | 0 | 0 | 0 | 0 | 0 | 0 |
| vitessio/vitess | 20 | 0 | 0 | 0 | 0 | 0 | 1 |
| DataDog/datadog-agent | 20 | 0 | 1 | 5 | 5 | 1 | 3 |
| **All** | 200 | 0 | 3 | 31 | 31 | 3 | 58 |

Merges failed by a wrong finding: **3/200 (2%)**.

| Kind of finding | Number | Right | Wrong | Unclear |
|---|--:|--:|--:|--:|
| `both-edited` (does not fail the check) | 58 | 1 | 57 | 0 |
| `broken-reference` | 29 | 0 | 29 | 0 |
| `duplicate-definition` | 2 | 0 | 2 | 0 |

## Why main broke

| Cause | Repairs | Reverts | Both | Share of real breaks |
|---|--:|--:|--:|--:|
| Two changes that don't fit together | 5 | 0 | 5 | 5/179 (3%) |
| One bad change | 15 | 16 | 31 | 31/179 (17%) |
| Configuration, CI, lint rule or dependency list | 39 | 3 | 42 | 42/179 (23%) |
| Something outside the repo changed | 6 | 2 | 8 | 8/179 (4%) |
| Stale generated file | 2 | 0 | 2 | 2/179 (1%) |
| Flaky test | 3 | 1 | 4 | 4/179 (2%) |
| Numeric limit | 1 | 0 | 1 | 1/179 (1%) |
| No reason given or not provable | 1 | 85 | 86 | 86/179 (48%) |
| Not a break | 27 | 24 | 51 |  |
| **All read** | 99 | 131 | 230 |  |

With the 4 clashes that are filed under a lint rule, a dependency list or a generated file, two changes that don't fit together are 9/179 (5%) of the real breaks.

## What was scanned and read

| Repo | Commits on main | Message matches | Dropped by the 48 h rule | Candidates | Read | Not read |
|---|--:|--:|--:|--:|--:|--:|
| payloadcms/payload | 4349 | 28 | 14 | 14 | 14 | 0 |
| novuhq/novu | 4590 | 55 | 15 | 40 | 40 | 0 |
| directus/directus | 1409 | 17 | 13 | 4 | 4 | 0 |
| RocketChat/Rocket.Chat | 3597 | 20 | 6 | 14 | 14 | 0 |
| pandas-dev/pandas | 4208 | 17 | 7 | 10 | 10 | 0 |
| pydantic/pydantic-ai | 5826 | 53 | 11 | 42 | 42 | 0 |
| langchain-ai/langchain | 5248 | 58 | 19 | 39 | 39 | 0 |
| hashicorp/nomad | 1679 | 10 | 5 | 5 | 5 | 0 |
| vitessio/vitess | 1651 | 8 | 4 | 4 | 4 | 0 |
| DataDog/datadog-agent | 18123 | 376 | 152 | 224 | 58 | 166 |
| **All** | 50680 | 642 | 246 | 396 | 230 | 166 |

## Every real break

| Repo | First | Second | Repair | What broke | Result | Why | Catchable |
|---|---|---|---|---|---|---|---|
| novu | [`4b0e6e204`](https://github.com/novuhq/novu/commit/4b0e6e204b06634c8f2cb715552c8472531aa0bc) | [`780c05c23`](https://github.com/novuhq/novu/commit/780c05c232515491faa7abb002a1c86987b585b7) | [`336e752ea`](https://github.com/novuhq/novu/commit/336e752eae69a50669cfd83c3f9299e146f01376) | `GeneratePreviewCommand.identifierOrInternalId`: the first change added an error log that reads two fields of a command; the second renamed both fields and all uses it knew | flagged | names both removed fields and the lines that still read them. Two more findings, about stepId in the dashboard, are not about the break |  |
| pandas | [`fcb882642`](https://github.com/pandas-dev/pandas/commit/fcb882642cf85795e7cfd313ef5f0348f1e56ee6) | [`6f3a217a4`](https://github.com/pandas-dev/pandas/commit/6f3a217a486355f1dc50860a01e2885228808fec) | [`c29e741d9`](https://github.com/pandas-dev/pandas/commit/c29e741d9cb62193fc0569dacf29c6e62e63f847) | `DataFrame.iterrows`: the first change added a test that calls a method; the second deprecated that method, and the tests treat its warning as an error | missed | the method still exists and takes the same arguments; it only gives a warning now, which this repo's test settings turn into an error | no |
| pydantic-ai | [`4d0f8fff2`](https://github.com/pydantic/pydantic-ai/commit/4d0f8fff2550cedec18e0dab3b4901779f1b34ee) | [`cad6cd2a9`](https://github.com/pydantic/pydantic-ai/commit/cad6cd2a9ca053e32610c4dff17792158dbbc040) | [`a64dc1496`](https://github.com/pydantic/pydantic-ai/commit/a64dc1496e57d247c29d5b2679ac3ba838d77e58) | `Graph.iter`: the first change made a method an async context manager; the second added an example to the docs, which the tests run, that uses it with a plain with | missed | the use is Python code inside a Markdown file, which yonk does not read as code | no |
| vitess | [`fb897e3c2`](https://github.com/vitessio/vitess/commit/fb897e3c2777e6f2c25583147b0f703f3055273c) | [`8b925baba`](https://github.com/vitessio/vitess/commit/8b925babab1695efe59c8232b39fb1a6fb833e1e) | [`c307c442f`](https://github.com/vitessio/vitess/commit/c307c442f03c40893f972a82b09fb29f01523340) | `sync`: the first change added a mutex to a file; the second replaced the wait group there, the last use of sync on its branch, and removed the import | conflict | yonk leaves the file in conflict where git merges it cleanly, so the pull request could not merge unseen |  |
| datadog-agent | [`a8c2777f7`](https://github.com/DataDog/datadog-agent/commit/a8c2777f7050224dbb2b062e5600e9424321c9e5) | [`b3da0c10a`](https://github.com/DataDog/datadog-agent/commit/b3da0c10af8067da41026724240c4153073037b7) | [`12105229e`](https://github.com/DataDog/datadog-agent/commit/12105229e37cfedebbb2132d51ae74b1404dc7bb) | `attributeServiceInstanceID`: the first change removed a constant with its last use; the second added a use of it | conflict | yonk leaves the file in conflict where git merges it cleanly, so the pull request could not merge unseen |  |

<!-- tables:end -->

## What the breaks have in common

No section here specifies a new check, because no miss looks catchable:

- pandas `DataFrame.iterrows`: one side deprecated a method, the other added a test that
  calls it. The code is legal. It fails only because the test settings of pandas turn
  warnings into errors.
- pydantic-ai `Graph.iter`: one side made a method an async context manager, the other
  added an example that uses it with a plain `with`. The example is Python code in a
  Markdown file, which the tests run and yonk does not read. Yonk did note that both sides
  edited `Graph.iter`, but a `both-edited` note never counts.

The one flagged break, novu's `identifierOrInternalId`, is a renamed field with a new use
of the old name. The two left in conflict are a Go import that one side removed and the
other needed (vitess `sync`), and a Go constant that one side removed and the other used
(datadog-agent `attributeServiceInstanceID`). `yonk check` lists the file as
conflicted but has no finding that fails and exits with 0, so a team that merges with git
and only looks at the exit code would not have been stopped.

## How it was done

The method, the rules and the code are those of the [first sample](../README.md#how-it-was-done),
as the [second](../second/README.md#how-it-was-done) used them. What differs:

1. **Rules first.** `repos.toml` was committed before any repo was cloned or scanned. Its
   rules differ from the second sample's only in the seed.
2. **Repos drawn, not picked.** `[choice]` in `repos.toml` holds a pool of 35 busy
   TypeScript, Python and Go repos that appear in no file under `bench/`, and the draw:
   sort each language by a hash of the seed and the name, take the first four, three and
   three. A repo could be replaced only if it could not be cloned or had fewer than 20
   ordinary merges. None was, and none for its low number of breaks.
3. **Reading.** All 230 candidates of the six rounds have a cause and a reason in
   `data/verdicts.toml`, committed before the first `yonk check` run and not changed since.
4. **Checking.** For all 9 breaks that ran and 200 of the 200 ordinary merges, git's own
   merge of base and head is exactly the tree that landed. No run ended in an error. One
   check could take 5,400 seconds instead of 600, as in the first sample's second run.
   Nothing from the repos was checked out, built or run.
5. **Commit.** The binary was built from this branch, whose Rust code is that of the commit
   above.

Commits with a coding agent's trailer, of the newest 60 first-parent commits at each
saved `head` (counted afterwards, and not used to choose):

| Repo | Commits of 60 |
|---|--:|
| novu | 59 |
| pandas | 30 |
| vitess | 12 |
| datadog-agent | 10 |
| directus | 7 |
| Rocket.Chat | 6 |
| payload | 1 |
| pydantic-ai | 1 |
| langchain | 0 |
| nomad | 0 |

## How to read the numbers

- **5, not 30.** Eight of the ten repos have fewer than 15 repairs that fit the rules, and
  five have fewer than 6. What was left unread are 166 reverts of datadog-agent. Few
  reverts give a reason, and none of the 131 read could be shown to be a clash.
- **Five repos gave no break:** payload, directus, Rocket.Chat, langchain and nomad. nomad
  gave only a clash with a lint rule.
- **"Flagged"** means a finding that fails the check names the real cause of the break. For
  the novu break two of the four findings do; the other two, about `stepId`, do not.
- **Conflict in that file** is not a finding. Yonk's own merge keeps a conflict that git's
  merge does not have, so a pull request merged with yonk would have stopped.
- **Clashes with a lint rule, a dependency list or a generated file** are kept apart
  (4 breaks). `yonk check` does not look for them and flags none.
- **No finding that failed an ordinary merge was right or unclear.** All 31, in 3 merges,
  are wrong. Of the 58 `both-edited` notes, which do not fail a merge, 1 is right.
- **Quiet repairs are missing.** Only commits whose message says so are found. Nothing was
  rebuilt: that main was broken is taken from the repair and the code.
- **One reader,** an AI agent, judged every candidate and finding.

## False alarms

Three merges, four causes, each with the smallest merge that shows it.

### `broken-reference`: a deleted Go name counts for TypeScript

novu [`f9e18d891`](https://github.com/novuhq/novu/commit/f9e18d8918c77679268e35511ecfb6b5d650cb47),
24 findings. Main deleted a generated Go server. Its types and fields have names such as
`Date`, `Number` and `StepTypeEnum`, and new uses of JavaScript's own `Date` in the branch
were reported as uses of the deleted type.

```go
// d.go, base and theirs; ours deleted the file
package p

type Date struct{ x int }
```

```ts
// a.ts, added by theirs
export const now = () => new Date();
```

**Fixed** (bead `yonk-1lp83.410`): a deleted name is now compared only with uses in files of
its own language, with TypeScript and JavaScript as one. All 9 breaks and 200 ordinary
merges were run again with yonk just before and just after the fix, without an error. The
only difference is that these 24 findings are gone: no new finding, and every break has the
findings it had. This merge now passes, so 2 of the 200 merges still fail wrongly, the
payload and the datadog-agent merge below.

### `broken-reference`: another declaration in a file the merge did not change

payload [`9a8769967`](https://github.com/payloadcms/payload/commit/9a8769967ceea55738f86bc39a750c5a906b6b57),
`slug`. The branch removed a member `slug` from a type in one test's generated file. Main
added a component that reads `slug` from its props. Many other types still declare `slug`,
but yonk looks for another declaration only in files that the merge changed. If the branch
also touches `o.ts` below, there is no finding.

```ts
// types.ts, base and ours; theirs has no `slug`
export interface P {
  slug: string;
  id: string;
}

// o.ts, the same in all three versions
export interface Q {
  slug: string;
  x: string;
}

// u.ts, ours; base and theirs have only `export {};`
export const f = (props: any) => {
  const { slug } = props;
  return slug;
};
```

### `broken-reference`: a field of a test's own table

datadog-agent [`edef109f1`](https://github.com/DataDog/datadog-agent/commit/edef109f14dbee395e884c05682d4238b3f2b887),
`name`, 3 findings. The branch deleted Go code with fields and parameters called `name`.
Main added tests with a table of cases that has a field `name` of its own.

```go
// p/d.go, base and ours; theirs deleted the file
package p

type D struct {
	name string
}
```

```go
// q/x_test.go, added by ours
package q

import "testing"

func TestX(t *testing.T) {
	for _, tt := range []struct {
		name string
	}{{name: "a"}} {
		t.Run(tt.name, nil)
	}
}
```

**Fixed** (bead `yonk-1lp83.411`): a use of a removed Go field or method now counts only if
it can be of the struct that lost it. Where the owner can't be told, it doesn't count if
another struct in reach has a field of that name. All 9 breaks and 200 ordinary merges were
run again with yonk just before and just after the fix, without an error. The only
difference is that these 3 findings are gone: no new finding, and every break has the
findings it had. With the other two fixes this merge now passes, so 1 of the 200 merges
still fails wrongly, the payload merge above.

### `duplicate-definition`: two `var ( … )` blocks in one Go package

The same datadog-agent merge, 2 findings. Each side put a `var` block into another file of
one package. The blocks declare different variables, but yonk takes the lines `var (` and
`)` for definitions and reports both as declared twice.

```go
// a.go, ours; base and theirs have no block
var (
	x = 1
)

// b.go of the same package, theirs; base and ours have no block
var (
	y = 1
)
```

**Fixed** (bead `yonk-1lp83.409`): only the names inside the blocks are compared now. All 9
breaks and 200 ordinary merges were run again with yonk just before and just after the fix,
without an error. The only difference is that these 2 findings are gone: no new finding, and
every break has the findings it had. This merge still fails on the three `name` findings
above, so after that fix 3 of the 200 merges still failed wrongly.

## Files

| File | What it is |
| --- | --- |
| `repos.toml` | The repos, how they were drawn, and the rules, fixed first. Every data file names its hash. |
| `collect.py`, `report.py` | The first sample's scripts, through the second's, pointed at this directory. |
| `data/` | The same files as in the first sample. |
| `test_third.py` | The second sample's tests, run on this data, and a few of its own: `python3 -m unittest discover -s bench/main-breaks/third`. No network. |

To repeat it: build yonk, then per repo run `scan`, `sample` and `check` with
`python3 -I bench/main-breaks/third/collect.py`. To test a newer yonk on the same merges,
run `resolve` and `check` as the first README says.
