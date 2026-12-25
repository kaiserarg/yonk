# Does `yonk check` flag the merges that broke main? The second sample

The [first sample](../README.md) took ten public repos, and its catchable misses
became the list of what to fix in `yonk check`. This is the same measurement on ten
other repos, half of them with many agent-written changes. The two samples are kept
apart and never added together.

**Result: it flags 7 of 25 real breaks, and wrongly fails 3 of 200 ordinary
merges.** In 4 more breaks yonk leaves the breaking file in conflict where git
merges it cleanly. Of the 14 it misses, 3 look catchable.

These are the same breaks and merges as in the first run, checked again with a newer
yonk:

| | First run | Now |
|---|--:|--:|
| Real breaks flagged | 3 of 25 | 7 of 25 |
| Breaking file left in conflict | 4 | 4 |
| Ordinary merges failed wrongly | 3 of 200 | 3 of 200 |

Since the first run, checks were also written for the misses of this sample. The number
of flagged breaks is therefore no fair test any more, here as in the first sample: a
fair one needs a third sample. The ordinary merges are a better test, but not an
untouched one: false alarms found on them in the first run have since been repaired.

The goal was 30 breaks. All six rounds of the stop rule gave 25.

Run with yonk 0.0.1, commit `68584aedd0eb967742a37945dc1634ffeed89b63` (the first run:
`16146b979c3784091983b00239d431c72ec84347`).

<!-- tables:start (report.py writes this part) -->

## 1. Real breaks: how many `yonk check` flags

| Repo | Real breaks | Flagged | Conflict in that file | Missed | Error | Share flagged |
|---|--:|--:|--:|--:|--:|--:|
| langfuse/langfuse | 0 | 0 | 0 | 0 | 0 | 0/0 |
| cline/cline | 0 | 0 | 0 | 0 | 0 | 0/0 |
| getsentry/sentry | 10 | 1 | 2 | 7 | 0 | 1/10 (10%) |
| grafana/grafana | 5 | 3 | 0 | 2 | 0 | 3/5 (60%) |
| microsoft/typescript-go | 0 | 0 | 0 | 0 | 0 | 0/0 |
| n8n-io/n8n | 1 | 0 | 0 | 1 | 0 | 0/1 (0%) |
| vllm-project/vllm | 4 | 2 | 0 | 2 | 0 | 2/4 (50%) |
| ray-project/ray | 5 | 1 | 2 | 2 | 0 | 1/5 (20%) |
| pingcap/tidb | 0 | 0 | 0 | 0 | 0 | 0/0 |
| istio/istio | 0 | 0 | 0 | 0 | 0 | 0/0 |
| **All** | 25 | 7 | 4 | 14 | 0 | **7/25 (28%)** |

Counting also the 18 breaks where the second half is only a lint rule, a dependency list or a generated file: 7/43 (16%) flagged (4 conflict, 32 missed, 0 error).

## 2. Ordinary merges: how often it cries wolf

| Repo | Merges | Error | Merges that fail the check | Findings that fail it | Of those wrong | Merges failed wrongly | `both-edited` notes |
|---|--:|--:|--:|--:|--:|--:|--:|
| langfuse/langfuse | 20 | 0 | 1 | 1 | 1 | 1 | 1 |
| cline/cline | 20 | 0 | 1 | 1 | 1 | 1 | 2 |
| getsentry/sentry | 20 | 0 | 0 | 0 | 0 | 0 | 10 |
| grafana/grafana | 20 | 0 | 1 | 1 | 1 | 1 | 6 |
| microsoft/typescript-go | 20 | 0 | 0 | 0 | 0 | 0 | 2 |
| n8n-io/n8n | 20 | 0 | 0 | 0 | 0 | 0 | 1 |
| vllm-project/vllm | 20 | 0 | 0 | 0 | 0 | 0 | 13 |
| ray-project/ray | 20 | 0 | 0 | 0 | 0 | 0 | 0 |
| pingcap/tidb | 20 | 0 | 0 | 0 | 0 | 0 | 2 |
| istio/istio | 20 | 0 | 0 | 0 | 0 | 0 | 1 |
| **All** | 200 | 0 | 3 | 3 | 3 | 3 | 38 |

Merges failed by a wrong finding: **3/200 (2%)**.

| Kind of finding | Number | Right | Wrong | Unclear |
|---|--:|--:|--:|--:|
| `both-edited` (does not fail the check) | 38 | 0 | 38 | 0 |
| `broken-reference` | 2 | 0 | 2 | 0 |
| `lockfile-mismatch` | 1 | 0 | 1 | 0 |

## Why main broke

| Cause | Repairs | Reverts | Both | Share of real breaks |
|---|--:|--:|--:|--:|
| Two changes that don't fit together | 23 | 2 | 25 | 25/389 (6%) |
| One bad change | 77 | 15 | 92 | 92/389 (24%) |
| Configuration, CI, lint rule or dependency list | 77 | 6 | 83 | 83/389 (21%) |
| Something outside the repo changed | 17 | 1 | 18 | 18/389 (5%) |
| Stale generated file | 3 | 1 | 4 | 4/389 (1%) |
| Flaky test | 3 | 1 | 4 | 4/389 (1%) |
| Numeric limit | 5 | 0 | 5 | 5/389 (1%) |
| No reason given or not provable | 1 | 157 | 158 | 158/389 (41%) |
| Not a break | 82 | 12 | 94 |  |
| **All read** | 288 | 195 | 483 |  |

With the 18 clashes that are filed under a lint rule, a dependency list or a generated file, two changes that don't fit together are 43/389 (11%) of the real breaks.

## What was scanned and read

| Repo | Commits on main | Message matches | Dropped by the 48 h rule | Candidates | Read | Not read |
|---|--:|--:|--:|--:|--:|--:|
| langfuse/langfuse | 8584 | 48 | 11 | 37 | 37 | 0 |
| cline/cline | 5771 | 106 | 35 | 71 | 47 | 24 |
| getsentry/sentry | 39779 | 597 | 91 | 506 | 79 | 427 |
| grafana/grafana | 21473 | 157 | 66 | 91 | 47 | 44 |
| microsoft/typescript-go | 2388 | 19 | 7 | 12 | 12 | 0 |
| n8n-io/n8n | 15792 | 68 | 26 | 42 | 42 | 0 |
| vllm-project/vllm | 22912 | 497 | 180 | 317 | 120 | 197 |
| ray-project/ray | 9617 | 193 | 81 | 112 | 86 | 26 |
| pingcap/tidb | 3931 | 14 | 8 | 6 | 6 | 0 |
| istio/istio | 2857 | 17 | 10 | 7 | 7 | 0 |
| **All** | 133104 | 1716 | 515 | 1201 | 483 | 718 |

## Every real break

| Repo | First | Second | Repair | What broke | Result | Why | Catchable |
|---|---|---|---|---|---|---|---|
| sentry | [`8a4f150b2`](https://github.com/getsentry/sentry/commit/8a4f150b21bbd8980efeb04fa2b2a7c44154ceb9) | [`39382465c`](https://github.com/getsentry/sentry/commit/39382465cef631972b74cc696747615eb7ca5365) | [`c90a30ba2`](https://github.com/getsentry/sentry/commit/c90a30ba26e4ea95da4ae7e7e3526d80654f951d) | `FormContext`: the first change turned default exports into named ones; the second added default imports of two of them. The repair is the revert; this commit lands the change again with the right imports | missed | a check for a default export that became a named one exists now, but it follows only relative paths; here the import uses the path alias sentry/* of tsconfig.json | yes |
| sentry | [`d70a53243`](https://github.com/getsentry/sentry/commit/d70a532434d78275acda9ca14c8d7e643fd2539b) | [`d098593b5`](https://github.com/getsentry/sentry/commit/d098593b5aa6465c462636a541111cfaf8351835) | [`4fd2146ae`](https://github.com/getsentry/sentry/commit/4fd2146aefbcb5480b0f2ff8eca51ab4c246f6bc) | `singleRunRerun.rerun`: the first change gave a callback an optional text argument and wrapped the buttons that call it; the second added a button that passes the callback directly, so the click event becomes that argument | missed | a function that took nothing now takes an optional text; only what the click passes to it changed | no |
| sentry | [`9eb9a3a09`](https://github.com/getsentry/sentry/commit/9eb9a3a09d3bfd8dde2efaafa10d427f0e0feea8) | [`190b8a49b`](https://github.com/getsentry/sentry/commit/190b8a49ba7e60e8bc986646441837d22a04561f) | [`d844f56c6`](https://github.com/getsentry/sentry/commit/d844f56c67201ca0a017c05e86674da8a2b88405) | `explore.confidence.layer_toggled`: the first change added a call of an analytics event; the second made dataset a required field of that event | missed | the required field belongs to a type that is looked up by the event's name in a call of trackAnalytics | no |
| sentry | [`e8928422c`](https://github.com/getsentry/sentry/commit/e8928422c29b73f92da56252b42c5bda59e2d584) | [`b07d949f9`](https://github.com/getsentry/sentry/commit/b07d949f92896525f326a82ec184c92468130dfc) | [`e2f1f1b56`](https://github.com/getsentry/sentry/commit/e2f1f1b56995614ce597d51f98921b7c98ad531b) | `tags[score.ratio.lcp,number]`: the first change renamed a query attribute, in the code and its tests; the second added a test that uses the old attribute | missed | the old attribute is part of a string that the test expects | no |
| sentry | [`e78d86d32`](https://github.com/getsentry/sentry/commit/e78d86d327c4ee19651478c92c1dc97bfb23d8d7) | [`7783aee2a`](https://github.com/getsentry/sentry/commit/7783aee2a80f5b0fe084147beccdbb36539ba876) | [`5e276392b`](https://github.com/getsentry/sentry/commit/5e276392bf87dca499b815990f006e8c9901ec9d) | `profilingOnboarding`: both changes added the same key to one object literal, in different places; TypeScript rejects the duplicate | conflict | yonk leaves the file in conflict where git merges it cleanly, so the pull request could not merge unseen |  |
| grafana | [`961211b21`](https://github.com/grafana/grafana/commit/961211b21a2e002e5863343b3042cc45b530e7cb) | [`40a9f7162`](https://github.com/grafana/grafana/commit/40a9f7162aafa59d659fcdea972f542ef3dee377) | [`30321a59a`](https://github.com/grafana/grafana/commit/30321a59a99887b4d2a6cbf1abad58d238982d5f) | `Store.GetFolders`: the first change turned the struct Store into an interface and moved its methods to StoreImpl; the second added a method to the struct Store and a call of it | flagged | names the type that became an interface and the method added to it |  |
| grafana | [`41075c37e`](https://github.com/grafana/grafana/commit/41075c37e613f815513b21856a570fbfd5f7247b) | [`2d5451849`](https://github.com/grafana/grafana/commit/2d545184948c83372d8bd9dfedb6c1d7a43e1146) | [`d553da533`](https://github.com/grafana/grafana/commit/d553da53371cf9d1abffe984aef97c2ea3c4dbf6) | `Build`: the first change gave a function another parameter; the second added a test that calls it without | flagged | names the call and the new parameter count |  |
| grafana | [`d15e1ad8d`](https://github.com/grafana/grafana/commit/d15e1ad8d06b3092f358d7965122593d296fc3e1) | [`c93fd3ee9`](https://github.com/grafana/grafana/commit/c93fd3ee9eb652cc2afbc72f6c4ad341828ebe92) | [`de50c5a49`](https://github.com/grafana/grafana/commit/de50c5a497a4c085462c5fb7cab5da1c438579f4) | `alertmanagerCrypto.secrets`: the first change moved a field of a struct into a struct it embeds; the second added tests that set the field in the old place | flagged | names the struct literals written for the removed field. A second finding, about expectedError, is wrong |  |
| grafana | [`7e0f33dc5`](https://github.com/grafana/grafana/commit/7e0f33dc5320dbfc0510ff8c8c53f45fd338a835) | [`46c8a51c7`](https://github.com/grafana/grafana/commit/46c8a51c7fdc1fe294ff7857d377b69c948721d5) | [`9927298e1`](https://github.com/grafana/grafana/commit/9927298e12f3ccf24cee1f44af58ae02e0e6a0dc) | `rulestore.GroupDelta`: the first change added tests that use a type; the second moved that type to another package | missed | the check for a moved Go name stays silent because two test files that also use GroupDelta call new() with a value (Go 1.26), which yonk's Go grammar can't parse; it counts them as unknown. Without those two files it is flagged | yes |
| ray | [`9d37814ef`](https://github.com/ray-project/ray/commit/9d37814eff9750233143a3905bd8dddbc9302eda) | [`bbbe9ef08`](https://github.com/ray-project/ray/commit/bbbe9ef08a896d6512f750e8b6aaf489b0a77dd5) | [`70f650131`](https://github.com/ray-project/ray/commit/70f6501316eef87f7f121ee000b220d394423750) | `AddEventRequest`: the first change added a test that builds a message; the second renamed that message type | conflict | yonk leaves the file in conflict where git merges it cleanly, so the pull request could not merge unseen |  |
| ray | [`9a3741e25`](https://github.com/ray-project/ray/commit/9a3741e250ff04b1e08d98c0ce65e9bb3000816b) | [`7cb74e845`](https://github.com/ray-project/ray/commit/7cb74e845b0a8edebed8d7e5d0c441474eab1a6e) | [`ced7913f0`](https://github.com/ray-project/ray/commit/ced7913f0a7101e88cd48fd6ed06cbcac2ec6528) | `StatsManager._stats_actor`: the first change replaced a method by two others; the second added calls of the old one | conflict | yonk leaves the file in conflict where git merges it cleanly, so the pull request could not merge unseen |  |
| sentry | [`2de66e0ad`](https://github.com/getsentry/sentry/commit/2de66e0ad4493f6220355cc737bb241c8ef21367) | [`799092310`](https://github.com/getsentry/sentry/commit/79909231058cc709ec3d831cf932209b2cc092f9) | [`75921c10c`](https://github.com/getsentry/sentry/commit/75921c10c6e1a8456bb4fe1567732643bb83899e) | `theme.errorText`: the first change removed a colour name from the theme and every use of it; the second added uses of it | missed | errorText was a key of an object that a function returns, which is spread into the theme; the use reads it as p.theme.errorText | no |
| sentry | [`c1b71531d`](https://github.com/getsentry/sentry/commit/c1b71531d1afb17f606f8f416b09ef67c3cb0a88) | [`95c6af2b6`](https://github.com/getsentry/sentry/commit/95c6af2b65c96aae0ac5c1506420949c98e0a66e) | [`a0a90e588`](https://github.com/getsentry/sentry/commit/a0a90e5881f4a86fef5b90eb9d6e49c93abf8d02) | `p50_if(span.duration,is_transaction,true)`: the first change gave the _if fields of a type one more part; the second added a page with fields in the old form | missed | the fields are strings, and the type that lists the allowed ones changed | no |
| grafana | [`f937dfdcc`](https://github.com/grafana/grafana/commit/f937dfdcc641308db9e18a5650b9d0a41ae887ae) | [`baecb5326`](https://github.com/grafana/grafana/commit/baecb53262dc6eaf7531aeb883ac680645c40b43) | [`5cef2a02f`](https://github.com/grafana/grafana/commit/5cef2a02f705528010acf437af07c3625b75f769) | `DashboardAPI.listDashboardHistory`: the first change added a test with a full stand-in for an interface; the second added three methods to that interface | missed | the stand-in is an object passed to a mock function; nothing in the file says which interface it must have | no |
| vllm | [`bc5fdc1e6`](https://github.com/vllm-project/vllm/commit/bc5fdc1e6a718aec4b76b47b69ec5e7cb3c2412a) | [`0b272a6e0`](https://github.com/vllm-project/vllm/commit/0b272a6e01ab49274ce392dc1684d52143d5fd8e) | [`efd0e7789`](https://github.com/vllm-project/vllm/commit/efd0e7789d879188a1e64a07b47a8d20fd97129e) | `enable_prompt_embeds`: the first change added a call of a test helper; the second gave that helper another required parameter | flagged | names the call and the new required parameter |  |
| vllm | [`a76df87db`](https://github.com/vllm-project/vllm/commit/a76df87db89bb87213f60cff817d5789796ee158) | [`70052fb92`](https://github.com/vllm-project/vllm/commit/70052fb924fbd633580308562d43b9df838ddf6d) | [`0b1a8bb1f`](https://github.com/vllm-project/vllm/commit/0b1a8bb1f6386dd0b60105f63cf67337cb775a56) | `lookup`: the first change makes a lookup return less than a full hit; the second added a test that expects the full number | missed | only the number that a lookup returns changed at run time | no |
| ray | [`3d29c4ccc`](https://github.com/ray-project/ray/commit/3d29c4ccc9182c44d3cfab08fb561cb7db74eea8) | [`bf595e32d`](https://github.com/ray-project/ray/commit/bf595e32d049503f5c1931c5b477647a06d191c2) | [`9dcb67dc9`](https://github.com/ray-project/ray/commit/9dcb67dc9ff20d9b9ae29875bb610273ba4149ed) | `ray.tests.authentication_test_utils`: the first change added a test that imports a helper module; the second moved that module | flagged | names the moved module and the added import of it from the old place |  |
| sentry | [`1ace6df9d`](https://github.com/getsentry/sentry/commit/1ace6df9d4838d7385e31a96b35457767fd7f4ac) | [`27785a282`](https://github.com/getsentry/sentry/commit/27785a282a9c2c233024103ff9f71f0561a5471a) | [`51eed24e9`](https://github.com/getsentry/sentry/commit/51eed24e9ae938ed8387f1e2c281f564848ebeaa) | `random`: the first change added a use of the random and logging modules; the second removed their imports with what had been the last uses. The repair is the revert; this commit lands the change again | conflict | yonk leaves the file in conflict where git merges it cleanly, so the pull request could not merge unseen |  |
| sentry | [`25645758e`](https://github.com/getsentry/sentry/commit/25645758ecc6b67a91b27128c6c9b48d9ac957f6) | [`4ae9830bf`](https://github.com/getsentry/sentry/commit/4ae9830bfac0302366dbd28e9fcbcb3aeb414d3c) | [`4a82a4dcd`](https://github.com/getsentry/sentry/commit/4a82a4dcde55bf80abffb5ca755111cdb5b4c9eb) | `"value":[0,0]`: the first change added a test that reads the raw output of a stand-in for the chart; the second made the stand-in print only values | missed | only the text that a stand-in component prints changed | no |
| sentry | [`0449c6cfe`](https://github.com/getsentry/sentry/commit/0449c6cfeb684fb89cd33a13fc567f331393352e) | [`0210bfc1b`](https://github.com/getsentry/sentry/commit/0210bfc1ba405d89bf35a724fc0e5ba86fdb6ab6) | [`30ae70ae9`](https://github.com/getsentry/sentry/commit/30ae70ae9be41b2a9f8961edf12f40cc0f520956) | `store_trace_metrics`: the first change added a test that calls a helper; the second replaced that helper and all its uses | flagged | names the replaced helper at the added call |  |
| n8n | [`6717fb3ba`](https://github.com/n8n-io/n8n/commit/6717fb3ba1affe276ab5ca2a2e4d510a5e8194ba) | [`0fe2f4d1d`](https://github.com/n8n-io/n8n/commit/0fe2f4d1d01935a39343220a5faf89026ebb8498) | [`f31d33cd1`](https://github.com/n8n-io/n8n/commit/f31d33cd10894f7d28b2c3265efadf1ae9b8a1fe) | `workflowsStore.setWorkflowExecutionData`: the first change moved a method out of a store; the second added a test that calls it on the store | missed | the method was a function inside a store and moved to another object; the call does not say which object has it | no |
| ray | [`75e6bbe0c`](https://github.com/ray-project/ray/commit/75e6bbe0c4743e09ba3581b47c87bebe9a402dcf) | [`61df0c350`](https://github.com/ray-project/ray/commit/61df0c350723183a0d5f01f5776a9a61a9a34eb9) | [`9b48f8ffa`](https://github.com/ray-project/ray/commit/9b48f8ffa0a82c18918b3138848b48986de0e47b) | `RayDriverJobExecutionEvent`: the first change renamed a message type and its class; the second added uses of the old names to a test | missed | C++ is not a language yonk reads; the file is merged line by line | no |
| vllm | [`dde9aca41`](https://github.com/vllm-project/vllm/commit/dde9aca41cd3ccceb1ffa902933b6678a09c83ce) | [`9499c949b`](https://github.com/vllm-project/vllm/commit/9499c949be17a8a10ac4176a33843e82469d2ff5) | [`143ee3b4c`](https://github.com/vllm-project/vllm/commit/143ee3b4c9eb7fd25b5343cf3d2621a0f1bfa7c7) | `is_quantized_kv_cache`: the first change added a model that imports a function; the second moved that function to another module | missed | the check for a moved name stays silent when the old module has a __getattr__; the one here only answers PIN_MEMORY | yes |
| vllm | [`69fdaffbc`](https://github.com/vllm-project/vllm/commit/69fdaffbcd8cb406a9750685370a831fe8978a0a) | [`dac9e9a64`](https://github.com/vllm-project/vllm/commit/dac9e9a6401103384aaef307970bcfb7ceec50b4) | [`2c9c07c85`](https://github.com/vllm-project/vllm/commit/2c9c07c85e56c799afffd5a671a8a0bace377a39) | `chat_completions::convert`: the first change added a use of a public Rust module from another module; the second made that module private | flagged | names the module that became private and the added path through it |  |
| ray | [`9ffdd7610`](https://github.com/ray-project/ray/commit/9ffdd7610ca03390fac42ae4ef9efce2717bd00e) | [`3663299f5`](https://github.com/ray-project/ray/commit/3663299f540d578a725f3a3a8abb3630af338b40) | [`e882d2d9e`](https://github.com/ray-project/ray/commit/e882d2d9e365fb8542565653adffa27edb25fc46) | `Panel.id`: both changes added dashboard panels with the numbers 78 and 79; a check at import wants each number once | missed | two list entries with the same number are legal code; only a check at import rejects them | no |

<!-- tables:end -->

## Kinds the misses have in common

What a check could catch, one kind per section, with the two changes of each break.
Each section with a "Say" line still has a miss and is the spec for one bead. Once the
bead is filed, its id goes into `data/outcomes.toml` as `bead`, next to the `kind` that
names the section. Every kind has a check now, and a section without a "Say" line has no
miss left.

### An import of a name that the module no longer has (TypeScript, Python)

- sentry `FormContext`: [`8a4f150b2`](https://github.com/getsentry/sentry/commit/8a4f150b21bbd8980efeb04fa2b2a7c44154ceb9) and [`39382465c`](https://github.com/getsentry/sentry/commit/39382465cef631972b74cc696747615eb7ca5365)
- ray `authentication_test_utils`: [`3d29c4ccc`](https://github.com/ray-project/ray/commit/3d29c4ccc9182c44d3cfab08fb561cb7db74eea8) and [`bf595e32d`](https://github.com/ray-project/ray/commit/bf595e32d049503f5c1931c5b477647a06d191c2)
- vllm `is_quantized_kv_cache`: [`dde9aca41`](https://github.com/vllm-project/vllm/commit/dde9aca41cd3ccceb1ffa902933b6678a09c83ce) and [`9499c949b`](https://github.com/vllm-project/vllm/commit/9499c949be17a8a10ac4176a33843e82469d2ff5)

One side moves a definition or a whole module, or turns a default export into a named
one; the other adds an import from the old place. The name still exists elsewhere in
the merge, so it does not count as deleted.

There are checks for all of these now, and ray's break is caught. The other two are
still missed:

- `FormContext`: the check follows only relative paths, and the import goes through a
  path alias (`sentry/*` in `tsconfig.json`). With a relative path it is flagged.
- `is_quantized_kv_cache`: the check says nothing about a module with a `__getattr__`.
  The one in `torch_utils` answers only `PIN_MEMORY` and raises for any other name.

- **Say:** "theirs moved `is_quantized_kv_cache` out of `vllm.utils.torch_utils`, but
  ours added an import of it from there."
- **Do not flag:** a module that still passes the name on (`export … from`, `export *`,
  an import in the old module or in `__init__.py`, a module `__getattr__` that may
  answer for the name), an import inside `try … except ImportError`, a path that does
  not lead to exactly one file of the merge, or an import that was already broken in the
  side that has it.

### A Go name used through a package that no longer declares it

- grafana `rulestore.GroupDelta`: [`7e0f33dc5`](https://github.com/grafana/grafana/commit/7e0f33dc5320dbfc0510ff8c8c53f45fd338a835) and [`46c8a51c7`](https://github.com/grafana/grafana/commit/46c8a51c7fdc1fe294ff7857d377b69c948721d5)

The same move, in Go: the type is now declared in another package of the merge.

There is a check for it now, but it misses this break. Two test files that also use
`GroupDelta` call `new` with a value (`new(models.UserUID("test-uid"))`, Go 1.26). Yonk's
Go grammar can't parse that, and the check says nothing when a file it can't read
mentions the name. With another function in place of `new`, the break is flagged.

- **Say:** "theirs moved `GroupDelta` out of package `store`, but ours added a use of
  `rulestore.GroupDelta`."
- **Do not flag:** a package that keeps an alias (`type GroupDelta = …`), a local
  variable with the package's name, a declaration left in a file with a build tag, or a
  package whose files the merge does not all show.

### A Go method on a type that became an interface

- grafana `Store.GetFolders`: [`961211b21`](https://github.com/grafana/grafana/commit/961211b21a2e002e5863343b3042cc45b530e7cb) and [`40a9f7162`](https://github.com/grafana/grafana/commit/40a9f7162aafa59d659fcdea972f542ef3dee377)

Caught now: the finding names the type and the method added to it.

### A path into a Rust module that became private

- vllm `chat_completions::convert`: [`69fdaffbc`](https://github.com/vllm-project/vllm/commit/69fdaffbcd8cb406a9750685370a831fe8978a0a) and [`dac9e9a64`](https://github.com/vllm-project/vllm/commit/dac9e9a6401103384aaef307970bcfb7ceec50b4)

Caught now: the finding names the module and the added path through it.

### A Python call that no longer fits when both sides changed the parameters

- vllm `_compare_sp`: [`bc5fdc1e6`](https://github.com/vllm-project/vllm/commit/bc5fdc1e6a718aec4b76b47b69ec5e7cb3c2412a) and [`0b272a6e0`](https://github.com/vllm-project/vllm/commit/0b272a6e01ab49274ce392dc1684d52143d5fd8e)

One side added an optional parameter and a call, the other a required parameter.

Caught now: the finding names the call and the new required parameter.

### What no check of names and shapes can see

The other misses need a type checker (sentry `rerun`, `layer_toggled`, `p50_if`, `theme.errorText`,
n8n, grafana `DashboardAPI`), a change in behaviour or text (sentry `score.ratio.lcp`
and the chart stand-in, vllm `lookup`, ray `Panel.id`) or C++ (ray
`RayDriverJobExecutionEvent`).

## How it was done

The method, the rules and the code are those of the [first sample](../README.md#how-it-was-done).
`collect.py` and `report.py` here load the first sample's scripts and point them at
this directory. What differs:

1. **Rules first.** `repos.toml` was committed before any repo was cloned. The
   rules differ in two values: the seed, and six rounds instead of four, because
   the first sample ran out of rounds at 27 breaks. No repo was swapped.
2. **Repos.** Ten active TypeScript, Python and Go repos that are not in the first
   sample. `agent_heavy` in `repos.toml` was set when the repos were picked. A later
   count of the newest 60 first-parent commits at each saved `head` differs from it.
   The file stays as it was, because every data file stores its hash.

   | Repo | `agent_heavy` | Commits of 60 with a coding agent's trailer |
   |---|---|--:|
   | langfuse | yes | 28 |
   | ray | no | 26 |
   | vllm | no | 25 |
   | typescript-go | yes | 19 |
   | sentry | yes | 14 |
   | n8n | no | 10 |
   | grafana | yes | 9 |
   | istio | no | 6 |
   | cline | yes | 4 |
   | tidb | no | 0 |

   The five highest are langfuse, ray, vllm, typescript-go and sentry, so half the
   sample is still agent-heavy, but not the half that was labelled so.
3. **Reading.** All 483 candidates of the six rounds have a cause and a reason in
   `data/verdicts.toml`, committed before the first `yonk check` run. One file name in
   a lock file clash was corrected right after, before the ray checks.
4. **Checking.** For all 43 breaks that ran and 199 of the 200 ordinary
   merges, git's own merge of base and head is exactly the tree that landed. Nothing
   from the repos was checked out, built or run. The second run used the same base and
   head for every merge.

## How to read the numbers

- **25, not 30.** Six rounds were the limit fixed beforehand. By then vllm was the only
  repo with repairs left to read.
- **Four repos gave no break:** langfuse, cline, istio and tidb. typescript-go gave
  only a clash with a generated file.
- **The breaks sit in few repos.** sentry, grafana and ray have 20 of the 25.
- **"Flagged"** means a finding that fails the check names a real cause of the break.
  A `both-edited` note never counts, even when it names the function that broke.
- **Conflict in that file** is not a finding. Yonk's own merge keeps a conflict that
  git's merge does not have, so a pull request merged with yonk would have stopped.
- **Clashes with a lint rule, a dependency list or a generated file** are kept apart
  (18 breaks). `yonk check` does not look for most of them and flags none.
- **Two repairs land a change again.** For sentry's `FormContext` and `random` breaks
  the commit that was read brings the change back; the repair in the table is the
  revert before it.
- **The false alarms are not fewer.** Of the 3 in the first run, `render` is gone, and
  `initialState` and the lock file are still there. `values` is new. See
  [below](#false-alarms-now).
- **Quiet repairs are missing, nothing was rebuilt, and one reader** judged every
  candidate and finding, as in the first sample.

## False alarms now

Three, each with the smallest merge that shows it. Every one is reported whichever side
is the base of the pull request. Files that are the same in all three versions are left
out.

### `broken-reference`: a key of a file's own object type

langfuse [`2ba080996`](https://github.com/langfuse/langfuse/commit/2ba080996b359a2c0aae98bde334b5c8c3e2f1e6),
`values`. Main deleted a story file with an interface that has a member `values`. The
branch added a test that reads `values` from a type of its own. Yonk counts the keys of
a `type X = { … }` or an `interface X { … }` as definitions only at the top level, and
only if each has a line of its own. It misses all keys of a type with two of them on one
line, and every key of an object type nested in another key's type, however that is laid
out. So to it nothing in the merge defines `values`. This merge is the nested case: the
key is in one arm of a union.

```ts
// chart.tsx, base and theirs; ours has only `export {};`
interface Series {
  values: number[];
}

// replay.test.ts, added by theirs
type Attr = {
  value: string | { kind: "array"; values: number[] };
};

export const f = (a: Attr) => (typeof a.value === "string" ? [] : a.value.values);
```

A type written on one line gives the same finding, with the same `chart.tsx`:

```ts
// replay.test.ts, added by theirs
type Attr = { values: number[] };

export const f = (a: Attr) => a.values;
```

So does `interface Attr { values: number[] }` on one line. With `values` on its own line
at the top level of either, there is no finding.

### `broken-reference`: a lost embedded type in a Go file turns off the filter for locals

grafana [`c05748321`](https://github.com/grafana/grafana/commit/c0574832126357dd554b14f1d0120b717edaec2e),
`initialState`. Main deleted a file with a top-level `initialState`. The branch added
tests with local variables of that name. Yonk tells the two apart, unless a Go file of
the merge lost an embedded type, whatever its name: then every use counts, also in
TypeScript. Here main removed a function from `pkg/server/wire_gen.go` whose parameter
is an interface that embeds `mock.TestingT`.

```ts
// a.ts, base and theirs; ours has `export const start = () => 1;`
const initialState = 1;
export const start = () => initialState;

// h.test.ts, added by theirs
test('x', () => {
  const initialState = 2;
  reduce(initialState);
});
```

```go
// w.go, base and theirs; ours keeps only `package p`
package p

type T struct{ S }
```

### `lockfile-mismatch`: a fault that main already had

cline [`ac81aeaf4`](https://github.com/cline/cline/commit/ac81aeaf4e9348d8cc9f55dccdfbb32769ad3c1e),
`cline`. After the branch left, main dropped `cline` from `evals/package.json` and not
from the lock file. So the lock file is out of date, but main caused that alone, and the
branch touched neither file.

```
package.json, base and theirs:  {"dependencies": {"a": "^1.0.0", "b": "^1.0.0"}}
package.json, ours:             {"dependencies": {"a": "^1.0.0"}}
package-lock.json, all three:   {"lockfileVersion": 3, "packages": {"": {"dependencies": {"a": "^1.0.0", "b": "^1.0.0"}}}}
x.md, added by theirs:          any text
```

## Files

| File | What it is |
| --- | --- |
| `repos.toml` | The repos and rules, fixed first. Every data file names its hash. |
| `collect.py`, `report.py` | The first sample's scripts, pointed at this directory. |
| `data/` | The same files as in the first sample. |
| `test_second.py` | The first sample's tests of saved data, run on this one, and a few of its own: `python3 -m unittest discover -s bench/main-breaks/second`. No network. |

To repeat it: build yonk, then per repo run `scan`, `sample` and `check` with
`python3 -I bench/main-breaks/second/collect.py`. To test a newer yonk on the same
merges, run `resolve` and `check` as the first README says.
