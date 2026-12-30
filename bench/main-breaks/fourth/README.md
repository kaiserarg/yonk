# Does `yonk check` flag the merges that broke main? The fourth sample

Checks and false-alarm repairs have been made from all of the [first](../README.md), the
[second](../second/README.md) and the [third sample](../third/README.md), so none of their
scores says how many new breaks Yonk would catch. This is the same measurement on twenty
other public repos that no check was written from. The four samples are kept apart and
never added together.

**Result: it flags 3 of 13 real breaks, and wrongly fails 1 of 200 ordinary
merges.** In 3 more breaks yonk leaves the breaking file in conflict where git
merges it cleanly. Of the 6 it misses, 1 look catchable.

**That is a poor catch rate.** Most breaks of this sample get no finding that names them,
and one more could not be run at all, because the change that broke main has no pull
request. Counting the 3 conflicts as stopped, 6 of 13 such merges would not have gone
through unseen.

**Thirteen breaks are few.** With 3 of 13, the true share flagged could be anywhere from
about 8% to 50% (95% interval). With 1 of 200, the true share of ordinary merges failed
wrongly is between about 0.1% and 2.8% (95% interval). The goal of the stop rule was 30
breaks; all six of its rounds gave 13.

This is a fair test only until checks are built from its misses, or its false alarms are
repaired. After that it shows, like the other three, that the listed cases were fixed.

Run with yonk 0.0.1, commit `0f5a1e48d17e32d1c0f9656dea3b132d740b1e69`.

<!-- tables:start (report.py writes this part) -->

## 1. Real breaks: how many `yonk check` flags

| Repo | Real breaks | Flagged | Conflict in that file | Missed | Error | Share flagged |
|---|--:|--:|--:|--:|--:|--:|
| lobehub/lobe-chat | 0 | 0 | 0 | 0 | 0 | 0/0 |
| triggerdotdev/trigger.dev | 0 | 0 | 0 | 0 | 0 | 0/0 |
| hoppscotch/hoppscotch | 0 | 0 | 0 | 0 | 0 | 0/0 |
| makeplane/plane | 0 | 0 | 0 | 0 | 0 | 0/0 |
| outline/outline | 0 | 0 | 0 | 0 | 0 | 0/0 |
| mastra-ai/mastra | 2 | 1 | 0 | 1 | 0 | 1/2 (50%) |
| vercel/ai | 4 | 1 | 0 | 3 | 0 | 1/4 (25%) |
| formbricks/formbricks | 0 | 0 | 0 | 0 | 0 | 0/0 |
| huggingface/diffusers | 0 | 0 | 0 | 0 | 0 | 0/0 |
| ibis-project/ibis | 0 | 0 | 0 | 0 | 0 | 0/0 |
| celery/celery | 0 | 0 | 0 | 0 | 0 | 0/0 |
| crewAIInc/crewAI | 0 | 0 | 0 | 0 | 0 | 0/0 |
| sympy/sympy | 0 | 0 | 0 | 0 | 0 | 0/0 |
| spyder-ide/spyder | 0 | 0 | 0 | 0 | 0 | 0/0 |
| dagger/dagger | 3 | 1 | 1 | 1 | 0 | 1/3 (33%) |
| rancher/rancher | 2 | 0 | 2 | 0 | 0 | 0/2 (0%) |
| thanos-io/thanos | 0 | 0 | 0 | 0 | 0 | 0/0 |
| open-policy-agent/opa | 1 | 0 | 0 | 1 | 0 | 0/1 (0%) |
| tailscale/tailscale | 1 | 0 | 0 | 0 | 1 | 0/1 (0%) |
| influxdata/telegraf | 0 | 0 | 0 | 0 | 0 | 0/0 |
| **All** | 13 | 3 | 3 | 6 | 1 | **3/13 (23%)** |

Counting also the 0 breaks where the second half is only a lint rule, a dependency list or a generated file: 3/13 (23%) flagged (3 conflict, 6 missed, 1 error).

## 2. Ordinary merges: how often it cries wolf

| Repo | Merges | Error | Merges that fail the check | Findings that fail it | Of those wrong | Merges failed wrongly | `both-edited` notes |
|---|--:|--:|--:|--:|--:|--:|--:|
| lobehub/lobe-chat | 10 | 0 | 0 | 0 | 0 | 0 | 0 |
| triggerdotdev/trigger.dev | 10 | 0 | 0 | 0 | 0 | 0 | 0 |
| hoppscotch/hoppscotch | 10 | 0 | 0 | 0 | 0 | 0 | 1 |
| makeplane/plane | 10 | 0 | 0 | 0 | 0 | 0 | 0 |
| outline/outline | 10 | 0 | 0 | 0 | 0 | 0 | 0 |
| mastra-ai/mastra | 10 | 0 | 0 | 0 | 0 | 0 | 0 |
| vercel/ai | 10 | 0 | 0 | 0 | 0 | 0 | 1 |
| formbricks/formbricks | 10 | 0 | 0 | 0 | 0 | 0 | 0 |
| huggingface/diffusers | 10 | 0 | 0 | 0 | 0 | 0 | 2 |
| ibis-project/ibis | 10 | 0 | 0 | 0 | 0 | 0 | 0 |
| celery/celery | 10 | 0 | 0 | 0 | 0 | 0 | 0 |
| crewAIInc/crewAI | 10 | 0 | 0 | 0 | 0 | 0 | 0 |
| sympy/sympy | 10 | 0 | 0 | 0 | 0 | 0 | 0 |
| spyder-ide/spyder | 10 | 0 | 0 | 0 | 0 | 0 | 0 |
| dagger/dagger | 10 | 0 | 0 | 0 | 0 | 0 | 0 |
| rancher/rancher | 10 | 0 | 0 | 0 | 0 | 0 | 1 |
| thanos-io/thanos | 10 | 0 | 0 | 0 | 0 | 0 | 1 |
| open-policy-agent/opa | 10 | 0 | 0 | 0 | 0 | 0 | 0 |
| tailscale/tailscale | 10 | 0 | 0 | 0 | 0 | 0 | 4 |
| influxdata/telegraf | 10 | 0 | 1 | 1 | 1 | 1 | 0 |
| **All** | 200 | 0 | 1 | 1 | 1 | 1 | 10 |

Merges failed by a wrong finding: **1/200 (0%)**.

| Kind of finding | Number | Right | Wrong | Unclear |
|---|--:|--:|--:|--:|
| `both-edited` (does not fail the check) | 10 | 0 | 10 | 0 |
| `broken-reference` | 1 | 0 | 1 | 0 |

## Why main broke

| Cause | Repairs | Reverts | Both | Share of real breaks |
|---|--:|--:|--:|--:|
| Two changes that don't fit together | 13 | 0 | 13 | 13/276 (5%) |
| One bad change | 75 | 6 | 81 | 81/276 (29%) |
| Configuration, CI, lint rule or dependency list | 64 | 0 | 64 | 64/276 (23%) |
| Something outside the repo changed | 13 | 2 | 15 | 15/276 (5%) |
| Stale generated file | 1 | 0 | 1 | 1/276 (0%) |
| Flaky test | 8 | 0 | 8 | 8/276 (3%) |
| Numeric limit | 0 | 0 | 0 | 0/276 (0%) |
| No reason given or not provable | 0 | 94 | 94 | 94/276 (34%) |
| Not a break | 49 | 14 | 63 |  |
| **All read** | 223 | 116 | 339 |  |

With the 0 clashes that are filed under a lint rule, a dependency list or a generated file, two changes that don't fit together are 13/276 (5%) of the real breaks.

## What was scanned and read

| Repo | Commits on main | Message matches | Dropped by the 48 h rule | Candidates | Read | Not read |
|---|--:|--:|--:|--:|--:|--:|
| lobehub/lobe-chat | 6561 | 39 | 8 | 31 | 31 | 0 |
| triggerdotdev/trigger.dev | 3388 | 31 | 18 | 13 | 13 | 0 |
| hoppscotch/hoppscotch | 625 | 2 | 1 | 1 | 1 | 0 |
| makeplane/plane | 1743 | 26 | 10 | 16 | 16 | 0 |
| outline/outline | 3964 | 25 | 12 | 13 | 13 | 0 |
| mastra-ai/mastra | 18893 | 251 | 61 | 190 | 120 | 70 |
| vercel/ai | 7640 | 35 | 11 | 24 | 24 | 0 |
| formbricks/formbricks | 2951 | 20 | 9 | 11 | 11 | 0 |
| huggingface/diffusers | 2352 | 25 | 12 | 13 | 13 | 0 |
| ibis-project/ibis | 1186 | 18 | 5 | 13 | 13 | 0 |
| celery/celery | 854 | 9 | 5 | 4 | 4 | 0 |
| crewAIInc/crewAI | 2253 | 12 | 5 | 7 | 7 | 0 |
| sympy/sympy | 1089 | 14 | 10 | 4 | 4 | 0 |
| spyder-ide/spyder | 669 | 1 | 0 | 1 | 1 | 0 |
| dagger/dagger | 3212 | 39 | 13 | 26 | 26 | 0 |
| rancher/rancher | 2294 | 37 | 19 | 18 | 18 | 0 |
| thanos-io/thanos | 416 | 1 | 0 | 1 | 1 | 0 |
| open-policy-agent/opa | 1862 | 13 | 5 | 8 | 8 | 0 |
| tailscale/tailscale | 3454 | 18 | 10 | 8 | 8 | 0 |
| influxdata/telegraf | 2743 | 36 | 29 | 7 | 7 | 0 |
| **All** | 68149 | 652 | 243 | 409 | 339 | 70 |

## Every real break

| Repo | First | Second | Repair | What broke | Result | Why | Catchable |
|---|---|---|---|---|---|---|---|
| ai | [`6accb1c93`](https://github.com/vercel/ai/commit/6accb1c932fd24a4eecd4ba175691396587cc651) | [`d9e04cbbf`](https://github.com/vercel/ai/commit/d9e04cbbfc928a352c9ca14ca6834abcab4d8bef) | [`53295a32a`](https://github.com/vercel/ai/commit/53295a32ac206051b29f755cb17c22d0d6452ae7) | `streamTextIterator`: the first change renamed a module and its function; the second added a test that mocks the old name | flagged | names the renamed function and the lines of the new test that still use it |  |
| ai | [`747698b2b`](https://github.com/vercel/ai/commit/747698b2b9eb7d01183678b2fad7b24684a23d11) | [`bfb756d83`](https://github.com/vercel/ai/commit/bfb756d839d435e3fd0afa22135c59d4587c79f2) | [`4c24f8bdc`](https://github.com/vercel/ai/commit/4c24f8bdcfcdda9abba421e7b0c3102fe6ee0f9a) | `content`: the first change added a test that expects empty content; the second made the content null and updated the tests it had | missed | a test expects the old value of a result | no |
| ai | [`e67d80ed8`](https://github.com/vercel/ai/commit/e67d80ed8f52648a83b33a48f244ed09c0484f1c) | [`6cca1126a`](https://github.com/vercel/ai/commit/6cca1126a3019f66e2943e9feb8ae42d15c76acd) | [`1e36b26e5`](https://github.com/vercel/ai/commit/1e36b26e5582e4c6f6c5e3ef3e77e76cfc323bb2) | `timeBetweenOutputTokensMs`: the first change added tests with full snapshots of the result; the second added a field to the result and updated the tests it had | missed | tests compare a whole result, which has a new field | no |
| ai | [`d68139c3b`](https://github.com/vercel/ai/commit/d68139c3bb6e6382e4190460bd7086408af6c85c) | [`23eb659f2`](https://github.com/vercel/ai/commit/23eb659f2c48dfff40336ec6c88356e4f40a0995) | [`ed18394a4`](https://github.com/vercel/ai/commit/ed18394a4ecfbcae8ff88fdef7f27d72ecd987f5) | `finish_reason`: the first change made a stream without a finish reason an error; the second added tests whose streams have none | missed | a new test's stream lacks what the code now requires | no |
| dagger | [`ee2f634bc`](https://github.com/dagger/dagger/commit/ee2f634bcc3cfa73b3ac64ee7ff49a682cae3699) | [`df8053379`](https://github.com/dagger/dagger/commit/df8053379c6720e1d0af202bfc1bf7eef0785723) | [`5becb3e69`](https://github.com/dagger/dagger/commit/5becb3e69e5bae13996d4c43f61ec44e7f69d986) | `dagger.Container`: the first change split the Go client and moved its types; the second added a test that uses the old ones | missed | the types the new test uses had moved to a package of their own, in a module that go.mod reaches by replace; yonk says nothing | yes |
| dagger | [`baffaefbc`](https://github.com/dagger/dagger/commit/baffaefbc570b873ba74a6196cdf445b3194bb4a) | [`3f0299a03`](https://github.com/dagger/dagger/commit/3f0299a03ab4a881bdaeb0b886b3c53327da4900) | [`4adae4936`](https://github.com/dagger/dagger/commit/4adae4936a4432f01f50b633a31f2c42d284bbee) | `userMod.ResultCallModule`: the first change added a use of a method; the second replaced that method with another | flagged | names the removed method and both lines that still call it |  |
| dagger | [`aa7a513e8`](https://github.com/dagger/dagger/commit/aa7a513e8aa49f4e7938b7a61baa47667abde931) | [`33310e94a`](https://github.com/dagger/dagger/commit/33310e94a845c17b9763949c611b9a2056a4d21e) | [`9f59bedb3`](https://github.com/dagger/dagger/commit/9f59bedb377b35332825ca6184c3546463b58814) | `identity.NewID`: the first change removed the use and import of a package; the second added a test that still calls it | conflict | yonk leaves the file in conflict where git merges it cleanly, so the pull request could not merge unseen. The four findings are about another name and are wrong |  |
| rancher | [`7420782f5`](https://github.com/rancher/rancher/commit/7420782f575719a51cde63d3ac937686165fb8cf) | [`c9add06ea`](https://github.com/rancher/rancher/commit/c9add06ea5e1dd46d2b82f5f9efc16b6d89436c3) | [`57688a205`](https://github.com/rancher/rancher/commit/57688a2055dec50001583ab57428a55794d46683) | `IsLogin`: the first change added uses of a constant; the second renamed the constant and every use it knew | conflict | yonk leaves the file in conflict where git merges it cleanly, so the pull request could not merge unseen |  |
| rancher | [`0bcd99f64`](https://github.com/rancher/rancher/commit/0bcd99f64355d382149a5b88754c3f1a2f96080d) | [`812c73d0f`](https://github.com/rancher/rancher/commit/812c73d0f9c7feaf85ab6beac23e03288a7e746c) | [`e69897f9b`](https://github.com/rancher/rancher/commit/e69897f9b6b5c5ea986667a19971c38104191908) | `TestGetPrivateRegistry`: the first change added a test function; the second added another of the same name to the same file | conflict | yonk leaves the file in conflict where git merges it cleanly, so the pull request could not merge unseen |  |
| opa | [`c3a407c5d`](https://github.com/open-policy-agent/opa/commit/c3a407c5d20852b2878b7cb8d1edd5c8f1c0e1bd) | [`e161170dd`](https://github.com/open-policy-agent/opa/commit/e161170dd970c583c09f01225255273e807a1c88) | [`532cf8c88`](https://github.com/open-policy-agent/opa/commit/532cf8c880dcda38206e9399ecb262663d32cf43) | `dateAdded`: the first change made a page sort its entries by a date field; the second added an entry without it | missed | the field is missing from an object in a list, in JavaScript without types | no |
| tailscale | [`ca79c1e09`](https://github.com/tailscale/tailscale/commit/ca79c1e09b4ba34a0b8f071835e1383ba397bdf0) | [`0e93fdea5`](https://github.com/tailscale/tailscale/commit/0e93fdea5a876ea57e2dc4ecf53445e58762d08e) | [`db07a3420`](https://github.com/tailscale/tailscale/commit/db07a342044973fad31ca13d6c6f5482988d1cc0) | `tsclient`: the first change added a function that uses a package; the second removed the package's import along with the uses it knew | error | the change that broke main has no pull request, so there is no branch to check |  |
| mastra | [`bb0fcd621`](https://github.com/mastra-ai/mastra/commit/bb0fcd6211a416cece10c20e11f6f3cb70b4c93b) | [`d2ac0b705`](https://github.com/mastra-ai/mastra/commit/d2ac0b705c184143ae9af79ffad282fbdd90fc6f) | [`ad1a04ff1`](https://github.com/mastra-ai/mastra/commit/ad1a04ff193ce66ca91f5d60ea4c54db398f4bbd) | `mastra.getLogger`: the first change made setting up a chat read the logger; the second added tests with a fake object that has no logger | missed | a fake object in a test lacks a method that the code now calls. The finding that fails the check is a stale lockfile, which is not this break | no |
| mastra | [`ed0c3e62e`](https://github.com/mastra-ai/mastra/commit/ed0c3e62e54aec49c9d5e8606964062971243e70) | [`99e0cea5c`](https://github.com/mastra-ai/mastra/commit/99e0cea5c80f9419f3bcb612bb2b2e6c4af5dcb8) | [`09eb01246`](https://github.com/mastra-ai/mastra/commit/09eb0124650bd5bca00b7d25b3a2c6db4fe61d72) | `MASTRA_PROJECTS_URL`: the first change renamed a constant and moved it; the second added a component that imports it from the old place | flagged | names the renamed constant and the component and test that still import it |  |

<!-- tables:end -->

## What the breaks have in common

Eight of the 13 are in test files only: one side added or changed a test that the other
side's change makes fail. Three of the misses fail only on what the code does: a value that
changed, a new field of a compared result, a stream that now needs an end marker. No check
that reads names and signatures sees those, nor a data entry without a field that a page
sorts by, nor a fake object without a method.

Of the flagged three, each is a name that one side renamed or removed while the other
added a use. Three more breaks ended as a conflict that `yonk check` lists but does
not fail on: it exits 0, so a team that merges with git and only looks at the exit code
would not have been stopped. Git merges the files of all
three cleanly.

## The one catchable miss

### A name moved out of a Go module reached by `replace`

dagger [`ee2f634bc`](https://github.com/dagger/dagger/commit/ee2f634bcc3cfa73b3ac64ee7ff49a682cae3699) moved the query
types of the Go SDK to a package of their own.
dagger [`df8053379`](https://github.com/dagger/dagger/commit/df8053379c6720e1d0af202bfc1bf7eef0785723) added a test that
used them from the old package. The SDK is a module of its own, which the repo's `go.mod`
reaches by `replace`.

**Say:** this `broken-reference`, as `yonk check` already does when the two packages are in
one module:

```go
// go.mod, the same in all three versions
module example.com/m

go 1.22

require lib.example/sdk v0.0.0

replace lib.example/sdk => ./sdk

// sdk/go.mod, the same in all three versions
module lib.example/sdk

go 1.22

// sdk/a.go, base and theirs; ours moves it to sdk/core/a.go, as package core
package sdk

type ReturnType string

// cmd/t.go, added by theirs
package main

import "lib.example/sdk"

var R sdk.ReturnType
```

**Do not flag:** the same three versions where `sdk` still declares `ReturnType`, as the
type or as an alias of `core.ReturnType`.

## False alarms

One ordinary merge and two merges of real breaks had a wrong finding that fails.

### `broken-reference`: a deleted Go name matched with another package's member

telegraf [`b7c0e7591`](https://github.com/influxdata/telegraf/commit/b7c0e7591), 1 finding,
`New`: the branch removed a `func New` of a plugin, and main added a call of `errors.New`.
The merge of dagger's [`9f59bedb3`](https://github.com/dagger/dagger/commit/9f59bedb3) break
has 4 findings of the same cause: a deleted type `Pipe`, and new calls of `os.Pipe`.

```go
// go.mod
module example.com/m

go 1.22

// p/a.go, base and theirs; ours removes the function
package p

func New() int { return 1 }

// q/b.go: base has `package q` only, theirs adds the rest
package q

import "errors"

var E = errors.New("x")
```

### `lockfile-mismatch`: a lockfile that was stale on main already

The merge of mastra's [`ad1a04ff1`](https://github.com/mastra-ai/mastra/commit/ad1a04ff1)
break. main had `@mastra/mcp` at `^2.10.0` in a `package.json` and at `^2.9.0` in its
lockfile, and the branch touched neither file. The finding is true of the tree, but the
merge did not cause it, so it fails every pull request until main is repaired.

```json
// s/package.json: base has "a": "^1.0.0", ours "^2.1.0", theirs leaves it
{ "name": "t", "dependencies": { "a": "^2.1.0" } }

// s/package-lock.json: base "^1.0.0", ours "^2.0.0", theirs leaves it
{ "name": "t", "lockfileVersion": 3,
  "packages": { "": { "name": "t", "dependencies": { "a": "^2.0.0" } } } }
```

The branch changes any other file.

## How it was done

The method, the rules and the code are those of the [first sample](../README.md#how-it-was-done),
as the [third](../third/README.md#how-it-was-done) used them. What differs:

1. **Rules first.** `repos.toml` was committed before any repo was cloned or scanned. Its
   rules differ from the third sample's in the seed and in 10 ordinary merges a repo where
   that had 20, so that twenty repos still give 200.
2. **Repos drawn.** `[choice]` in `repos.toml` holds a pool of 49 busy TypeScript, Python
   and Go repos that appeared in no file under `bench/`, and the draw: sort each language
   by a hash of the seed and the name, take the first eight, six and six. None was replaced.
3. **Reading.** All 339 candidates of the six rounds have a cause and a reason in
   `data/verdicts.toml`, committed before the first `yonk check` run and not changed since.
   Where the message, the file names and the commits before it left no doubt, the reason
   rests on those alone; diffs and pull request heads were read where two changes could
   have clashed.
4. **Checking.** For all 12 breaks that ran and 200 of the 200 ordinary merges, git's own
   merge of base and head is exactly the tree that landed. One run ended in an error: the
   tailscale change that broke main landed without a pull request. One check could take
   5,400 seconds instead of 600. Nothing from the repos was checked out, built or run.
5. **Commit.** The binary was built from this branch, whose Rust code is that of the commit
   above. The clones were kept outside this repo and deleted afterwards.

## How to read the numbers

- **13, not 30.** Most repos have fewer than 30 repairs that fit the rules. Only mastra has
  more than six rounds read: 70 of its candidates were not.
- **"Flagged"** means a finding that fails the check names the real cause of the break.
- **Conflict in that file** is not a finding. Yonk's own merge keeps a conflict that git's
  merge does not have, so a pull request merged with yonk would have stopped.
- **No clash with only a lint rule, a dependency list or a generated file** could be shown
  to come from two changes (0 breaks).
- **Reverts seldom say why.** 94 candidates, all reverts, have no reason given.
- **Quiet repairs are missing.** Only commits whose message says so are found. Nothing was
  rebuilt: that main was broken is taken from the repair and the code.
- **One reader,** an AI agent, judged every candidate and finding.

## Files

| File | What it is |
| --- | --- |
| `repos.toml` | The repos, how they were drawn, and the rules, fixed first. Every data file names its hash. |
| `collect.py`, `report.py` | The first sample's scripts, through the third's, pointed at this directory. |
| `data/` | The same files as in the first sample. |
| `test_fourth.py` | The second sample's tests, run on this data, and a few of its own: `python3 -m unittest discover -s bench/main-breaks/fourth`. No network. |

To repeat it: build yonk, then per repo run `scan`, `sample` and `check` with
`python3 -I bench/main-breaks/fourth/collect.py`.
