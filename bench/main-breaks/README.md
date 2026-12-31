# Does `yonk check` flag the merges that broke main?

Two changes that each pass their tests can break main once both are in. This
measures, on ten busy public repos, how many of those breaks `yonk check` flags
when it is given the base and head the second pull request had, and how often it
fails an ordinary merge for no reason.

**Result: it flags 13 of 27 real breaks, and wrongly fails 0 of 200 ordinary
merges.** In 3 more breaks yonk leaves the breaking file in conflict where git
merges it cleanly. Of the 10 it misses, 0 look catchable.

These are the same breaks and merges as in the first run, checked again with a newer
yonk (0.0.1, commit `fe477b59bce2c6e161e17c0a14b9eefb337ca438`, a build of the change that made
`yonk check` follow index files):

| | First run | Now |
|---|--:|--:|
| Real breaks flagged | 6 of 27 | 13 of 27 |
| Breaking file left in conflict | 2 | 3 |
| Ordinary merges failed wrongly | 3 of 200 | 0 of 200 |

Many of the checks added in between were written for the misses of this sample, so the
number of flagged breaks shows that they work here, not how many other breaks they
catch. The [second sample](second/README.md) has the same comparison.

<!-- tables:start (report.py writes this part) -->

## 1. Real breaks: how many `yonk check` flags

| Repo | Real breaks | Flagged | Conflict in that file | Missed | Error | Share flagged |
|---|--:|--:|--:|--:|--:|--:|
| microsoft/vscode | 4 | 3 | 1 | 0 | 0 | 3/4 (75%) |
| vercel/next.js | 6 | 3 | 1 | 2 | 0 | 3/6 (50%) |
| backstage/backstage | 1 | 0 | 0 | 0 | 1 | 0/1 (0%) |
| supabase/supabase | 2 | 2 | 0 | 0 | 0 | 2/2 (100%) |
| home-assistant/core | 4 | 1 | 1 | 2 | 0 | 1/4 (25%) |
| apache/airflow | 0 | 0 | 0 | 0 | 0 | 0/0 |
| mlflow/mlflow | 0 | 0 | 0 | 0 | 0 | 0/0 |
| kubernetes/kubernetes | 0 | 0 | 0 | 0 | 0 | 0/0 |
| open-telemetry/opentelemetry-collector-contrib | 5 | 2 | 0 | 3 | 0 | 2/5 (40%) |
| temporalio/temporal | 5 | 2 | 0 | 3 | 0 | 2/5 (40%) |
| **All** | 27 | 13 | 3 | 10 | 1 | **13/27 (48%)** |

Counting also the 14 breaks where the second half is only a lint rule, a dependency list or a generated file: 13/41 (32%) flagged (3 conflict, 24 missed, 1 error).

## 2. Ordinary merges: how often it cries wolf

| Repo | Merges | Error | Merges that fail the check | Findings that fail it | Of those wrong | Merges failed wrongly | `both-edited` notes |
|---|--:|--:|--:|--:|--:|--:|--:|
| microsoft/vscode | 20 | 0 | 0 | 0 | 0 | 0 | 0 |
| vercel/next.js | 20 | 0 | 0 | 0 | 0 | 0 | 0 |
| backstage/backstage | 20 | 0 | 0 | 0 | 0 | 0 | 1 |
| supabase/supabase | 20 | 0 | 0 | 0 | 0 | 0 | 0 |
| home-assistant/core | 20 | 0 | 0 | 0 | 0 | 0 | 0 |
| apache/airflow | 20 | 0 | 0 | 0 | 0 | 0 | 0 |
| mlflow/mlflow | 20 | 0 | 0 | 0 | 0 | 0 | 4 |
| kubernetes/kubernetes | 20 | 0 | 0 | 0 | 0 | 0 | 4 |
| open-telemetry/opentelemetry-collector-contrib | 20 | 0 | 0 | 0 | 0 | 0 | 0 |
| temporalio/temporal | 20 | 0 | 0 | 0 | 0 | 0 | 5 |
| **All** | 200 | 0 | 0 | 0 | 0 | 0 | 14 |

Merges failed by a wrong finding: **0/200 (0%)**.

| Kind of finding | Number | Right | Wrong | Unclear |
|---|--:|--:|--:|--:|
| `both-edited` (does not fail the check) | 14 | 2 | 12 | 0 |

## Why main broke

| Cause | Repairs | Reverts | Both | Share of real breaks |
|---|--:|--:|--:|--:|
| Two changes that don't fit together | 26 | 1 | 27 | 27/369 (7%) |
| One bad change | 79 | 31 | 110 | 110/369 (30%) |
| Configuration, CI, lint rule or dependency list | 64 | 24 | 88 | 88/369 (24%) |
| Something outside the repo changed | 23 | 23 | 46 | 46/369 (12%) |
| Stale generated file | 9 | 0 | 9 | 9/369 (2%) |
| Flaky test | 3 | 3 | 6 | 6/369 (2%) |
| Numeric limit | 2 | 0 | 2 | 2/369 (1%) |
| No reason given or not provable | 1 | 80 | 81 | 81/369 (22%) |
| Not a break | 74 | 26 | 100 |  |
| **All read** | 281 | 188 | 469 |  |

With the 14 clashes that are filed under a lint rule, a dependency list or a generated file, two changes that don't fit together are 41/369 (11%) of the real breaks.

## What was scanned and read

| Repo | Commits on main | Message matches | Dropped by the 48 h rule | Candidates | Read | Not read |
|---|--:|--:|--:|--:|--:|--:|
| microsoft/vscode | 29526 | 462 | 127 | 335 | 80 | 255 |
| vercel/next.js | 10999 | 209 | 78 | 131 | 66 | 65 |
| backstage/backstage | 5791 | 32 | 14 | 18 | 18 | 0 |
| supabase/supabase | 10598 | 103 | 36 | 67 | 48 | 19 |
| home-assistant/core | 34522 | 180 | 74 | 106 | 46 | 60 |
| apache/airflow | 16495 | 393 | 197 | 196 | 80 | 116 |
| mlflow/mlflow | 7928 | 77 | 36 | 41 | 41 | 0 |
| kubernetes/kubernetes | 6478 | 67 | 33 | 34 | 26 | 8 |
| open-telemetry/opentelemetry-collector-contrib | 9633 | 70 | 23 | 47 | 42 | 5 |
| temporalio/temporal | 3432 | 44 | 22 | 22 | 22 | 0 |
| **All** | 135402 | 1637 | 640 | 997 | 469 | 528 |

## Every real break

| Repo | First | Second | Repair | What broke | Result | Why | Catchable |
|---|---|---|---|---|---|---|---|
| temporal | [`78caedeb6`](https://github.com/temporalio/temporal/commit/78caedeb6caaa86a94609614f364c592a7036888) | [`d3f19af9c`](https://github.com/temporalio/temporal/commit/d3f19af9c1a50964fc61163335da28ec767a5e3f) | [`a1d8c7249`](https://github.com/temporalio/temporal/commit/a1d8c7249e8d4097d8903129fbb1f7432eb6773e) | `uuid.New`: the first change swapped the uuid package, so New() no longer returns a string; the second added a test that passes uuid.New() as a string | missed | New still exists; only its return type changed, with the package it comes from | no |
| temporal | [`c9b66a5f8`](https://github.com/temporalio/temporal/commit/c9b66a5f8a64b939990bfbeee7e4c36eaa50f91c) | [`0526ccbe8`](https://github.com/temporalio/temporal/commit/0526ccbe85dd82f6018feb43350fbbe99ebf4c8b) | [`3e01afd89`](https://github.com/temporalio/temporal/commit/3e01afd894bf1aa75c9d8ce2d8102364a0ea5158) | `UpdatedNodes`: the first change added a test that counts one saved node; the second stopped saving nodes that did not change | missed | only the number of saved nodes changed at run time | no |
| temporal | [`fdbae5048`](https://github.com/temporalio/temporal/commit/fdbae504851673bbe9f00d8f253fde7e0ad950b4) | [`5ab79219a`](https://github.com/temporalio/temporal/commit/5ab79219a40dd2974767e104f57c78dfe7918354) | [`899a0fbdb`](https://github.com/temporalio/temporal/commit/899a0fbdb644c4c11d0dffa7bbd16433c59fef68) | `err`: each change added its own "err :=" in the same test function; together the second one declares nothing new, which Go rejects | flagged | names the := that declares nothing new, with its line |  |
| temporal | [`ceb1cc107`](https://github.com/temporalio/temporal/commit/ceb1cc1071b1fd37f8a2cd8ef5ed3e4333245cc2) | [`adf694f82`](https://github.com/temporalio/temporal/commit/adf694f823cfedb05d78fb955df92f5ac9c5a48c) | [`baa033892`](https://github.com/temporalio/temporal/commit/baa033892586df799bb48ceb03d947ac87c35a13) | `RegisterNamespace`: the first change added two calls of a test helper; the second gave that helper a new first parameter | flagged | names the call and the new parameter count |  |
| temporal | [`281ae1fcf`](https://github.com/temporalio/temporal/commit/281ae1fcf103dd60364123660776f40cd0c3fcca) | [`ed67aadf6`](https://github.com/temporalio/temporal/commit/ed67aadf612b42d50347bb0bf3ec397229046984) | [`280a03492`](https://github.com/temporalio/temporal/commit/280a0349228c432c892824069c9ddbb33b6086da) | `OverrideDynamicConfig`: the first change moved the suite to a base type without the old helpers; the second added a test that uses them | missed | the methods still exist on the old base type; the suite no longer embeds it | no |
| supabase | [`b0e31be89`](https://github.com/supabase/supabase/commit/b0e31be89a3fbc557fc9bcf1bc3a39507f4db2e4) | [`d11705ded`](https://github.com/supabase/supabase/commit/d11705ded0164a7463a7a15e5475bf8794fbe5b0) | [`e73811f1c`](https://github.com/supabase/supabase/commit/e73811f1c823a2a02de81ef872606da853b09fb9) | `useTrackExperimentExposure`: the first change deleted an unused hook file; the second added an import of it. Found through a follow-up commit that names both and the repair | flagged | names both files that import the deleted hook |  |
| supabase | [`737b8595f`](https://github.com/supabase/supabase/commit/737b8595f2576d1887654e0d11b717737d5ebf2e) | [`d2ed60da2`](https://github.com/supabase/supabase/commit/d2ed60da2728a0aeffe1351463cab4bf56819541) | [`510475401`](https://github.com/supabase/supabase/commit/5104754018966296247a85cd4116e35dbe02aec9) | `AnalyticsResponse`: the first change renamed a generated API type; the second added a test that looks it up by the old name | flagged | names the lookup by the old name in the added test; the index file that passes the type on under a new name is in neither change, and is read from the merged tree |  |
| opentelemetry-collector-contrib | [`f68e846f0`](https://github.com/open-telemetry/opentelemetry-collector-contrib/commit/f68e846f003e2bc8787dd12f5b755b3490ec67da) | [`d69fe50d2`](https://github.com/open-telemetry/opentelemetry-collector-contrib/commit/d69fe50d272b0e053d65179faef08524863e3f71) | [`488a12f31`](https://github.com/open-telemetry/opentelemetry-collector-contrib/commit/488a12f31790920f8d8974dbbbff98a103450b02) | `tailSamplingSpanProcessor`: the first change added a test that casts the processor to its type; the second made the factory return another type | missed | the type still exists; the value now has another type | no |
| opentelemetry-collector-contrib | [`489a35a76`](https://github.com/open-telemetry/opentelemetry-collector-contrib/commit/489a35a76d8825bf018892f6be11856cf7925d6a) | [`e03d5214d`](https://github.com/open-telemetry/opentelemetry-collector-contrib/commit/e03d5214d44ff17ff5200aa724965ca2a1033e91) | [`dbb4bd456`](https://github.com/open-telemetry/opentelemetry-collector-contrib/commit/dbb4bd456583047ce754156ba3ee277e956c5544) | `NewIsRootSpanFactoryNew`: the first change added a test that calls a function; the second renamed that function | flagged | names the renamed function at the added uses; the changelog file (.yaml) that mentions the old name no longer hides it |  |
| opentelemetry-collector-contrib | [`b61bcf64b`](https://github.com/open-telemetry/opentelemetry-collector-contrib/commit/b61bcf64ba8378e0b2efc13bc4ddb6a592e7030f) | [`6a0b9159b`](https://github.com/open-telemetry/opentelemetry-collector-contrib/commit/6a0b9159b7f0e952903bd5cb9c427b2b4a56ef07) | [`2ea82d958`](https://github.com/open-telemetry/opentelemetry-collector-contrib/commit/2ea82d958cf06b196e80d5513f4a17adb1a36ee2) | `TraceData.Lock`: the first change removed the mutex embedded in TraceData; the second added a file that calls trace.Lock() | flagged | names the lost embedded sync.Mutex and the added calls of Lock and Unlock |  |
| opentelemetry-collector-contrib | [`c9e3f1ab8`](https://github.com/open-telemetry/opentelemetry-collector-contrib/commit/c9e3f1ab8cc431ca4c2970e188d8575706e43df9) | [`008704628`](https://github.com/open-telemetry/opentelemetry-collector-contrib/commit/0087046281afca6f7607703841fd8cecbc778dae) | [`07a9611f4`](https://github.com/open-telemetry/opentelemetry-collector-contrib/commit/07a9611f4b814f5f267d33f76f71758f559c1365) | `TLSSetting`: the first change updated a dependency that renamed a field, and all uses; the second added tests with the old field name | missed | the field was renamed in a dependency, whose code is not in the merge. It was flagged before only because the same change renamed a field of that name in another struct of this repo; the check no longer takes one for the other | no |
| opentelemetry-collector-contrib | [`b4ee7bee7`](https://github.com/open-telemetry/opentelemetry-collector-contrib/commit/b4ee7bee77c8fcbf36f6a92bd430ada982262fca) | [`20a49b7d9`](https://github.com/open-telemetry/opentelemetry-collector-contrib/commit/20a49b7d9a3771ddce731f375d5f6d60690cb722) | [`765ed69d4`](https://github.com/open-telemetry/opentelemetry-collector-contrib/commit/765ed69d45e1220dfedb7ebdad8df5d09c9e73a5) | `MaxSizeItems`: the first change updated a dependency that turned two number fields into pointers; the second added a test that assigns numbers | missed | the field's type changed in a dependency, whose code is not in the merge | no |
| backstage | [`9e22c4b09`](https://github.com/backstage/backstage/commit/9e22c4b09b11cc6a6a5635b4f0c588fb4e01438b) | [`ecbec0988`](https://github.com/backstage/backstage/commit/ecbec098837c7e544bcda19ed28a44394a12b7c7) | [`394fa9f40`](https://github.com/backstage/backstage/commit/394fa9f40a3d600753f8eeefff5d6d4d1a0ebbeb) | `verifyRevocationClient`: the first change made a method take an object; the second, from a private fork, added tests that pass a string | error | not run: the second change is a cherry-pick from a private fork, with no pull request to take a base and head from |  |
| next.js | [`202bba599`](https://github.com/vercel/next.js/commit/202bba5998789d038a007f1fc67b1d90ee89602e) | [`0b9fffb18`](https://github.com/vercel/next.js/commit/0b9fffb187e26102a983fb57f152c8311e47b0a1) | [`6ebc729c8`](https://github.com/vercel/next.js/commit/6ebc729c8012aa7e8bf84c1d651c08d9ddc5e4b7) | `active_worker_threads`: the first change added a required field to a Rust enum variant; the second added a crate whose test builds that variant without it | flagged | names the enum variant, the added field and the literal without it |  |
| next.js | [`43381ce4f`](https://github.com/vercel/next.js/commit/43381ce4ff05755f8a77463055d645742c384395) | [`c8d36d159`](https://github.com/vercel/next.js/commit/c8d36d159e6d981d889e69e6ddc706312f6126d1) | [`2b2c8f2f7`](https://github.com/vercel/next.js/commit/2b2c8f2f7d46439f8137e68f3ad9e7052efc9ab2) | `generate_source_map`: the first change removed a parameter from a Rust function; the second added a call that passes it | flagged | names the removed variable at the added call |  |
| next.js | [`a430936c7`](https://github.com/vercel/next.js/commit/a430936c7f803767335eab151b294d69524621a2) | [`9e71bba0a`](https://github.com/vercel/next.js/commit/9e71bba0a0c85b04e306b4cd34c640f7a6b3b321) | [`2293d650f`](https://github.com/vercel/next.js/commit/2293d650f544881c36907a1f92881439096acff9) | `computeCacheBustingSearchParam`: the first change made a function async; the second added a call without await | flagged | names the function that became async and the added call without await |  |
| next.js | [`3eb1d035a`](https://github.com/vercel/next.js/commit/3eb1d035a6f19da1eb3755261e7da841fe9682b8) | [`eecc5f1c8`](https://github.com/vercel/next.js/commit/eecc5f1c86d6cbf0a037aa03c0c7da5883a1fc02) | [`f92b159e5`](https://github.com/vercel/next.js/commit/f92b159e57845db7a269817e04fc51dacf3e7689) | `Page`: the first change replaced the imported names Page and Route by a namespace import; the second added a test that uses the bare names | conflict | yonk leaves the file in conflict where git merges it cleanly, so the pull request could not merge unseen |  |
| next.js | [`fac43733b`](https://github.com/vercel/next.js/commit/fac43733becb2e2cb0b45081a05127c331b81692) | [`84112add6`](https://github.com/vercel/next.js/commit/84112add6093585add91bfa157960e7db453908c) | [`00161ce1a`](https://github.com/vercel/next.js/commit/00161ce1a3bc7d609afa30236d643d6fb98994ec) | `chunk_groups`: the first change turned a Rust field from an index set into a Vec; the second added a call that only the set has | missed | get_index is a method of an outside type; the field's type changed | no |
| next.js | [`a76406870`](https://github.com/vercel/next.js/commit/a764068701ce0102ed70cdf3550b622f0003a40a) | [`680081dc7`](https://github.com/vercel/next.js/commit/680081dc7bd7110835219fbf918899e4cf809594) | [`596443802`](https://github.com/vercel/next.js/commit/596443802d3f8616b46dca2007a8c5393110f6fb) | `zero_before_accessor`: the first change made tests emit short export names by default; the second added a test that expects the original names | missed | only the names the compiler emits changed | no |
| core | [`e8a36f712`](https://github.com/home-assistant/core/commit/e8a36f7128339fb86da37761fcb60332667cde17) | [`7cf3cba27`](https://github.com/home-assistant/core/commit/7cf3cba27bec95fc6dfeaeb68b79471ddaaee1b7) | [`cd7fe836b`](https://github.com/home-assistant/core/commit/cd7fe836b0278fb8a818d058009ab96ef6968b54) | `MagicMock`: the first change dropped an import that had no more uses; the second added tests that use it. A lint rule clash in another file was repaired in the same commit | conflict | yonk leaves the file in conflict where git merges it cleanly, so the pull request could not merge unseen |  |
| core | [`27625a946`](https://github.com/home-assistant/core/commit/27625a946b8ea5dc4982b10c4e24b4f0288e3fc3) | [`2fe8e7727`](https://github.com/home-assistant/core/commit/2fe8e772733a1290e7757191fd6df7981fe20467) | [`9222c8f8f`](https://github.com/home-assistant/core/commit/9222c8f8fc113c3f679f0c402b57a0f1f95f6dba) | `NoboBaseEntity.__init__`: the first change gave a base class two more constructor parameters; the second added a subclass that passes one | flagged | names another clash that the same repair fixed: c369f973abfc (#178465) took via_device out of the DeviceInfo type, and the second change still passes it. That fails the type check. The device registry still knows the key as deprecated, but raises an error when core code passes it. The constructor call itself, which fails first at run time, is not reported |  |
| core | [`942bf2ef7`](https://github.com/home-assistant/core/commit/942bf2ef783f6c8a7dad738b9b5be45186577228) | [`cdd3ce428`](https://github.com/home-assistant/core/commit/cdd3ce428fcd5ca5aaed7d5576ca34f115d3ce55) | [`4aade14c9`](https://github.com/home-assistant/core/commit/4aade14c9ef30ae90afb0af0c1d0ec03f77db965) | `growth_mode::state::standard`: the first change moved a text key to a shared one; the second added an entry that refers to the old key. A stale snapshot elsewhere was repaired in the same commit | missed | the reference is a string in a JSON file, in this project's own format | no |
| core | [`ffba27173`](https://github.com/home-assistant/core/commit/ffba2717335e3c1b6593ef6ed5395c016b1689db) | [`aace0b0e0`](https://github.com/home-assistant/core/commit/aace0b0e0beb555017ca94489fa0de08c06ce4c8) | [`52da429fb`](https://github.com/home-assistant/core/commit/52da429fb6cab96b6e7e8de697b304dd970516ac) | `AbstractOAuth2Implementation`: the first change split a base class and made a helper return the new, wider one; the second passes that result to a function typed with the old one | missed | both names exist; the returned type is now wider than the parameter's | no |
| vscode | [`e409efdad`](https://github.com/microsoft/vscode/commit/e409efdad9deda8d4b95324d8db17cf15f933645) | [`b756565b4`](https://github.com/microsoft/vscode/commit/b756565b44f1a885b103e00207eeed82c46b54f2) | [`490adb69a`](https://github.com/microsoft/vscode/commit/490adb69a02d06615804ef53e67bf42985bb941e) | `ActionType.SessionResponsePart`: the first change added a use of an enum member; the second renamed that member | flagged | names the renamed enum member at the added use |  |
| vscode | [`6b7767410`](https://github.com/microsoft/vscode/commit/6b77674102534acce3bf5b4a29fe7b745fe40598) | [`6101c499f`](https://github.com/microsoft/vscode/commit/6101c499fea6cbd6c7b1c08ffedc3eb7d3cb1430) | [`b0008540d`](https://github.com/microsoft/vscode/commit/b0008540dd7776da5ecfa5f0709af5b98b8a3d93) | `_groupModel`: the first change added a use of a private field; the second removed the field | flagged | names the removed field at the added use |  |
| vscode | [`194bb1f17`](https://github.com/microsoft/vscode/commit/194bb1f17d45dbaae7083d1a4c10485155dbdff4) | [`49fd0a2d0`](https://github.com/microsoft/vscode/commit/49fd0a2d0d276d6d9a90c195a5c6d1aabe7a1813) | [`9c5e7fa81`](https://github.com/microsoft/vscode/commit/9c5e7fa8128531c86cb5b4f8118de806a21f0ccf) | `Codicon.extensionLarge`: the first change renamed an icon; the second added a use of the old name | flagged | names the renamed icon at the added use, and the object that Codicon spreads it from |  |
| vscode | [`2a71cb14b`](https://github.com/microsoft/vscode/commit/2a71cb14b38985064f1e641b90dd06fe006c0431) | [`320585af4`](https://github.com/microsoft/vscode/commit/320585af4f452d804f9fe106e113aac96e67148a) | [`2f157094c`](https://github.com/microsoft/vscode/commit/2f157094cb495a990fcfe9043c37db2c1526cbd6) | `enableConfigDiscovery`: both changes added the same key to one object literal, in different places; TypeScript rejects the duplicate | conflict | yonk leaves the object literal in conflict, with the key once on each side, where git merges it cleanly |  |

<!-- tables:end -->

## How it was done

1. **Rules first.** `repos.toml` (repos, dates, message patterns, seed, stop rule)
   was committed before any repo was cloned. No repo was swapped.
2. **Candidates.** `collect.py scan` walks main's first-parent chain from December
   2024 to November 2026 and keeps commits whose message says they repair or
   revert something, if a commit from the 48 hours before touched the same files.
   They are read in an order fixed by the seed, up to 60 repairs and 20 reverts per
   repo.
3. **Reading.** Every candidate has a cause and a reason in `data/verdicts.toml`,
   committed before the first `yonk check` run. A break is kept only if two merged
   changes were each fine alone: the first one's tree has no bad use, the second
   one's branch still has what it relies on, and that branch did not contain the
   first change yet.
4. **Checking.** For a merge commit the head is its second parent, for a squash
   merge `refs/pull/N/head`. For all 40 breaks that ran and 198 of the 200 ordinary
   merges, git's own merge of base and head is exactly the tree that landed. Nothing
   from the repos was checked out, built or run. The second run used the same base and
   head for every merge.
5. **Ordinary merges.** The first 20 pull request merges per repo in seeded order
   where main had moved since the branch left it. Every finding was judged from the
   code (`data/judgements.toml`).

## How to read the numbers

- **27, not 30.** All four rounds of the stop rule gave 27 kept breaks.
- **"Flagged"** means a finding that fails the check names a real cause of the break.
  One of the 13 (nobo_hub) names a second clash that the same repair fixed, not the
  clash recorded before the run: `via_device` left the `DeviceInfo` type, while the
  device registry still knows it as deprecated and raises an error when core code
  passes it. Counting only the recorded clashes, it is 12 of 27.
- **One break is no longer flagged.** `TLSSetting` was renamed in a dependency, whose code
  the check doesn't see. An earlier run flagged it by luck, because the same change also
  renamed a field of that name in another struct of the repo. The check no longer takes
  one for the other. `AnalyticsResponse` is new, so the number is still 13.
- **"Error"** is a run without a result. It counts in the total, never as a miss.
  The one error is a change from a private fork that has no pull request.
- **Clashes with a lint rule, a dependency list or a generated file** are kept apart
  (14 breaks). `yonk check` does not look for them and flags none.
- **Quiet repairs are missing.** Only commits whose message says so are found, so
  these are the breaks people wrote about. The shares of causes describe those
  messages, not all of main's history.
- **Nothing was rebuilt.** That main was broken is taken from the repair and the
  code, not from a failed build.
- **One reader** judged every candidate and finding.
- **The 3 false alarms of the first run are gone.** They had one cause: a name was
  compared without what it belongs to. `fmt.Errorf` and `t.Logf` matched a deleted
  method and field of the same name, and a local `saved` matched a deleted field.
- **Large merges are heavy.** When main is thousands of files ahead, one check took
  minutes, and in the first run more than 6 GB. The second run used `collect.py`'s own
  check with a limit of 5,400 seconds in place of 600, several merges at once. One merge
  needed the longer limit: `ac968f40d` of kubernetes, with 751 seconds.

## False alarms now

None in this sample. The second sample has [three](second/README.md#false-alarms-now).

## A type behind an index file

Supabase's `AnalyticsResponse` (yonk-z9wn5.15) was the one miss that looked catchable. It
is flagged now. The check gets only the files that the merge changed, so it lost the type
when an unchanged index file passed it on:

```ts
// types/index.ts, the same in all three versions
import type { components as platformComponents } from './platform'
export type { platformComponents }
// app/m.test.ts, added by one side; the other renamed AnalyticsResponse in platform.d.ts
import type { platformComponents } from '../types'
type R = platformComponents['schemas']['AnalyticsResponse']
```

Such a file is now read from the merged tree and followed, for at most five files. Two more
things hid this break: one version of `platform.d.ts` is over the 1 MiB that the checks
read, and the test file has `importOriginal<typeof import('common')>()`, which the
TypeScript grammar can't read.

## Files

| File | What it is |
| --- | --- |
| `repos.toml` | The repos and rules, fixed first. Every data file names its hash. |
| `collect.py` | `scan`, `sample`, `resolve` and `check`, one repo at a time. Needs the network. |
| `report.py` | Rebuilds the tables above from `data/`, offline. `--check` fails if they are stale. |
| `data/<repo>/candidates.json`, `sample.json`, `checks.json` | Raw data per repo. |
| `data/verdicts.toml` | The cause of every candidate read, with the evidence for each kept break. |
| `data/outcomes.toml` | What `yonk check` did with each break, why, and whether a miss looks catchable. |
| `data/judgements.toml` | Right or wrong, for each finding on the ordinary merges. |
| `test_main_breaks.py` | `python3 -m unittest discover -s bench/main-breaks`. No network. |

To repeat it: build yonk, then per repo run `scan`, `sample` and `check` with
`python3 -I bench/main-breaks/collect.py`. Run few repos at once. To test a newer yonk
on the same merges, run only `resolve` with every merge of `sample.json`, which fetches
the pull request heads into a new clone, and then `check`.
