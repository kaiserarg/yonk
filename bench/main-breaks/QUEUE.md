# Which of the merges that broke main does `yonk queue` keep off it?

[README.md](README.md) found 27 pairs of changes that were each fine alone and broke
main together, and ran `yonk check` on them. Here each pair goes through `yonk queue`
as two pull requests, in both orders, on the last commit of main that had neither.

**Result: the queue keeps 15 of 27 broken pairs off main for the real break, in either
order: 12 by the check and 3 by a conflict.** In the first run it was 9 of 27, 7 by the
check and 2 by a conflict. 0 more pairs are kept off for a finding that says nothing about
the break; it was 6. The other 12 land and would have broken main, as many as before, but
not the same ones. Of 200 ordinary pull requests, the queue wrongly rejects 0; it was 4,
all for `both-edited` alone.

These pairs changed, each in both orders:

- **Landed before, now kept off by the check:** `9c5e7fa812` (vscode), `6ebc729c80`
  (next.js), `dbb4bd4565` and `07a9611f4b` (opentelemetry-collector-contrib).
- **Kept off for something else before, now for the real break:** `899a0fbdb6` (temporal)
  by the check, `2f157094cb` (vscode) by a conflict.
- **Kept off for something else before, now landing:** `596443802d` (next.js),
  `5104754018` (supabase), `4aade14c9e` (home-assistant), `488a12f317`
  (opentelemetry-collector-contrib). Only `both-edited` had kept them off.
- **Ordinary, wrongly rejected before, now landing:** `1df2a4ed82` and `fd4399f1fc`
  (mlflow), `b9e0f9d10a` and `59d65dad34` (kubernetes).
- **Ordinary, still rightly rejected, for another reason:** `633096acc1` (temporal), by a
  conflict instead of `both-edited`. Git leaves conflicts there too.

<!-- tables:start (report.py writes this part) -->

## Real pairs: totals

| Order | Pairs | Kept off main for the real break | By the check | By a conflict | Kept off for something else | Both landed | Error |
|---|--:|--:|--:|--:|--:|--:|--:|
| As they landed (first, second) | 27 | 15/27 (56%) | 12 | 3 | 0 | 12 | 0 |
| The other way round (second, first) | 27 | 15/27 (56%) | 12 | 3 | 0 | 12 | 0 |

Kept off for the real break in both orders: 15. In one order only: 0.

The same yonk without a queue, `yonk check` on the base the second change really had: a finding other than `both-edited` in 13 pairs, the breaking file in conflict in 3, neither in 10, not run in 1.

## Ordinary pairs: totals

| Repo | Pairs | PRs queued | Pairs in error | Ejected by the check | Ejected by a conflict | Of all ejected: also without the other PR | Wrong, only `both-edited` | Wrong, other | Unclear |
|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| microsoft/vscode | 10 | 20 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| vercel/next.js | 10 | 20 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| backstage/backstage | 10 | 20 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| supabase/supabase | 10 | 20 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| home-assistant/core | 10 | 20 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| apache/airflow | 10 | 20 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| mlflow/mlflow | 10 | 20 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| kubernetes/kubernetes | 10 | 20 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| open-telemetry/opentelemetry-collector-contrib | 10 | 20 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| temporalio/temporal | 10 | 20 | 0 | 0 | 1 | 1 | 0 | 0 | 0 |
| **All** | 100 | 200 | 0 | 0 | 1 | 1 | 0 | 0 | 0 |

Wrong ejections: **0 of 200 PRs**, in 0/100 (0%) of the pairs.

## Every real pair

| Repo | First (PR 1) | Second (PR 2) | What broke | Order 1-2 | Order 2-1 | Finding |
|---|---|---|---|---|---|---|
| vscode | [`e409efdad`](https://github.com/microsoft/vscode/commit/e409efdad9deda8d4b95324d8db17cf15f933645) | [`b756565b4`](https://github.com/microsoft/vscode/commit/b756565b44f1a885b103e00207eeed82c46b54f2) | `ActionType.SessionResponsePart` | **kept off, by the check** | **kept off, by the check** | 1-2: PR 2 out: `both-edited`, `broken-reference`; first: `ActionType.SessionResponsePart` was renamed or deleted by theirs, but ours added 1 use of it that the merge kept (clashes with PR #1). Names the break: yes. names the renamed enum member at the added use<br>2-1: PR 1 out: `both-edited`, `broken-reference`; first: `ActionType.SessionResponsePart` was renamed or deleted by ours, but theirs added 1 use of it that the merge kept (clashes with PR #2). Names the break: yes. names the renamed enum member at the added use |
| vscode | [`6b7767410`](https://github.com/microsoft/vscode/commit/6b77674102534acce3bf5b4a29fe7b745fe40598) | [`6101c499f`](https://github.com/microsoft/vscode/commit/6101c499fea6cbd6c7b1c08ffedc3eb7d3cb1430) | `_groupModel` | **kept off, by the check** | **kept off, by the check** | 1-2: PR 2 out: `both-edited` x2, `broken-reference`; first: `_groupModel` was renamed or deleted by theirs, but ours added 1 use of it that the merge kept. Names the break: yes. names the removed field at the added use<br>2-1: PR 1 out: `both-edited` x2, `broken-reference`; first: `_groupModel` was renamed or deleted by ours, but theirs added 1 use of it that the merge kept (clashes with PR #2). Names the break: yes. names the removed field at the added use |
| vscode | [`194bb1f17`](https://github.com/microsoft/vscode/commit/194bb1f17d45dbaae7083d1a4c10485155dbdff4) | [`49fd0a2d0`](https://github.com/microsoft/vscode/commit/49fd0a2d0d276d6d9a90c195a5c6d1aabe7a1813) | `Codicon.extensionLarge` | **kept off, by the check** | **kept off, by the check** | 1-2: PR 2 out: `broken-reference`; first: `Codicon.extensionLarge` was renamed or deleted by ours in `codiconsLibrary`, which `Codicon` spreads, but theirs added 1 use of it that the merge kept (clashes with PR #1). Names the break: yes. names the renamed icon at the added use<br>2-1: PR 1 out: `broken-reference`; first: `Codicon.extensionLarge` was renamed or deleted by theirs in `codiconsLibrary`, which `Codicon` spreads, but ours added 1 use of it that the merge kept (clashes with PR #2). Names the break: yes. names the renamed icon at the added use |
| vscode | [`2a71cb14b`](https://github.com/microsoft/vscode/commit/2a71cb14b38985064f1e641b90dd06fe006c0431) | [`320585af4`](https://github.com/microsoft/vscode/commit/320585af4f452d804f9fe106e113aac96e67148a) | `enableConfigDiscovery` | **kept off, by a conflict** | **kept off, by a conflict** | 1-2: PR 2 out: conflict in `src/vs/platform/agentHost/node/copilot/copilotAgent.ts`. Names the break: yes. yonk leaves the file that breaks in conflict where git merges it cleanly; each side added the same key to one object literal<br>2-1: PR 1 out: conflict in `src/vs/platform/agentHost/node/copilot/copilotAgent.ts`. Names the break: yes. yonk leaves the file that breaks in conflict where git merges it cleanly; each side added the same key to one object literal |
| next.js | [`202bba599`](https://github.com/vercel/next.js/commit/202bba5998789d038a007f1fc67b1d90ee89602e) | [`0b9fffb18`](https://github.com/vercel/next.js/commit/0b9fffb187e26102a983fb57f152c8311e47b0a1) | `active_worker_threads` | **kept off, by the check** | **kept off, by the check** | 1-2: PR 2 out: `missing-field`; first: ours added field `active_worker_threads` to `TraceRow::MemorySample`, but theirs added 1 `TraceRow::MemorySample` literal written for the old fields that the merge kept (clashes with PR #1). Names the break: yes. names the added field and the literal in the new crate's test that lacks it<br>2-1: PR 1 out: `missing-field`; first: theirs added field `active_worker_threads` to `TraceRow::MemorySample`, but ours added 1 `TraceRow::MemorySample` literal written for the old fields that the merge kept (clashes with PR #2). Names the break: yes. names the added field and the literal in the new crate's test that lacks it |
| next.js | [`43381ce4f`](https://github.com/vercel/next.js/commit/43381ce4ff05755f8a77463055d645742c384395) | [`c8d36d159`](https://github.com/vercel/next.js/commit/c8d36d159e6d981d889e69e6ddc706312f6126d1) | `generate_source_map` | **kept off, by the check** | **kept off, by the check** | 1-2: PR 2 out: `both-edited` x6, `broken-reference`; first: local `generate_source_map` of function `get_browser_runtime_code` was renamed or removed in ours, but the merged function still has 1 use of it, added in theirs (clashes with PR #1). Names the break: yes. the broken-reference finding names the removed variable at the added use; the six both-edited ones do not<br>2-1: PR 1 out: `both-edited` x6, `broken-reference`; first: local `generate_source_map` of function `get_browser_runtime_code` was renamed or removed in theirs, but the merged function still has 1 use of it, added in ours (clashes with PR #2). Names the break: yes. the broken-reference finding names the removed variable at the added use; the six both-edited ones do not |
| next.js | [`a430936c7`](https://github.com/vercel/next.js/commit/a430936c7f803767335eab151b294d69524621a2) | [`9e71bba0a`](https://github.com/vercel/next.js/commit/9e71bba0a0c85b04e306b4cd34c640f7a6b3b321) | `computeCacheBustingSearchParam` | **kept off, by the check** | **kept off, by the check** | 1-2: PR 2 out: `arity-mismatch`; first: `computeCacheBustingSearchParam` was made async by ours, but theirs added 1 call that uses its result without `await` (clashes with PR #1). Names the break: yes. names the function made async and the added call without await<br>2-1: PR 1 out: `arity-mismatch`; first: `computeCacheBustingSearchParam` was made async by theirs, but ours added 1 call that uses its result without `await` (clashes with PR #2). Names the break: yes. names the function made async and the added call without await |
| next.js | [`3eb1d035a`](https://github.com/vercel/next.js/commit/3eb1d035a6f19da1eb3755261e7da841fe9682b8) | [`eecc5f1c8`](https://github.com/vercel/next.js/commit/eecc5f1c86d6cbf0a037aa03c0c7da5883a1fc02) | `Page` | **kept off, by a conflict** | **kept off, by a conflict** | 1-2: PR 2 out: conflict in `test/e2e/app-dir/segment-cache/basic/segment-cache-basic.test.ts`. Names the break: yes. yonk leaves the file that breaks in conflict where git merges it cleanly<br>2-1: PR 1 out: conflict in `test/e2e/app-dir/segment-cache/basic/segment-cache-basic.test.ts`. Names the break: yes. yonk leaves the file that breaks in conflict where git merges it cleanly |
| next.js | [`fac43733b`](https://github.com/vercel/next.js/commit/fac43733becb2e2cb0b45081a05127c331b81692) | [`84112add6`](https://github.com/vercel/next.js/commit/84112add6093585add91bfa157960e7db453908c) | `chunk_groups` | landed | landed |  |
| next.js | [`a76406870`](https://github.com/vercel/next.js/commit/a764068701ce0102ed70cdf3550b622f0003a40a) | [`680081dc7`](https://github.com/vercel/next.js/commit/680081dc7bd7110835219fbf918899e4cf809594) | `zero_before_accessor` | landed | landed |  |
| backstage | [`9e22c4b09`](https://github.com/backstage/backstage/commit/9e22c4b09b11cc6a6a5635b4f0c588fb4e01438b) | [`ecbec0988`](https://github.com/backstage/backstage/commit/ecbec098837c7e544bcda19ed28a44394a12b7c7) | `verifyRevocationClient` | landed | landed |  |
| supabase | [`b0e31be89`](https://github.com/supabase/supabase/commit/b0e31be89a3fbc557fc9bcf1bc3a39507f4db2e4) | [`d11705ded`](https://github.com/supabase/supabase/commit/d11705ded0164a7463a7a15e5475bf8794fbe5b0) | `useTrackExperimentExposure` | **kept off, by the check** | **kept off, by the check** | 1-2: PR 2 out: `broken-reference` x6; first: `disabled` was renamed or deleted by ours, but theirs added 2 uses of it that the merge kept (clashes with PR #1). Names the break: yes. two of the six findings name the deleted hook at its added uses; the other four (disabled, name, slug) are wrong<br>2-1: PR 1 out: `broken-reference` x6; first: `disabled` was renamed or deleted by theirs, but ours added 2 uses of it that the merge kept (clashes with PR #2). Names the break: yes. two of the six findings name the deleted hook at its added uses; the other four (disabled, name, slug) are wrong |
| supabase | [`737b8595f`](https://github.com/supabase/supabase/commit/737b8595f2576d1887654e0d11b717737d5ebf2e) | [`d2ed60da2`](https://github.com/supabase/supabase/commit/d2ed60da2728a0aeffe1351463cab4bf56819541) | `AnalyticsResponse` | landed | landed |  |
| core | [`e8a36f712`](https://github.com/home-assistant/core/commit/e8a36f7128339fb86da37761fcb60332667cde17) | [`7cf3cba27`](https://github.com/home-assistant/core/commit/7cf3cba27bec95fc6dfeaeb68b79471ddaaee1b7) | `MagicMock` | **kept off, by a conflict** | **kept off, by a conflict** | 1-2: PR 2 out: conflict in `tests/components/solaredge/test_sensor.py`. Names the break: yes. yonk leaves the file that breaks in conflict where git merges it cleanly<br>2-1: PR 1 out: conflict in `tests/components/solaredge/test_sensor.py`. Names the break: yes. yonk leaves the file that breaks in conflict where git merges it cleanly |
| core | [`27625a946`](https://github.com/home-assistant/core/commit/27625a946b8ea5dc4982b10c4e24b4f0288e3fc3) | [`2fe8e7727`](https://github.com/home-assistant/core/commit/2fe8e772733a1290e7757191fd6df7981fe20467) | `NoboBaseEntity.__init__` | landed | landed |  |
| core | [`942bf2ef7`](https://github.com/home-assistant/core/commit/942bf2ef783f6c8a7dad738b9b5be45186577228) | [`cdd3ce428`](https://github.com/home-assistant/core/commit/cdd3ce428fcd5ca5aaed7d5576ca34f115d3ce55) | `growth_mode::state::standard` | landed | landed |  |
| core | [`ffba27173`](https://github.com/home-assistant/core/commit/ffba2717335e3c1b6593ef6ed5395c016b1689db) | [`aace0b0e0`](https://github.com/home-assistant/core/commit/aace0b0e0beb555017ca94489fa0de08c06ce4c8) | `AbstractOAuth2Implementation` | landed | landed |  |
| opentelemetry-collector-contrib | [`f68e846f0`](https://github.com/open-telemetry/opentelemetry-collector-contrib/commit/f68e846f003e2bc8787dd12f5b755b3490ec67da) | [`d69fe50d2`](https://github.com/open-telemetry/opentelemetry-collector-contrib/commit/d69fe50d272b0e053d65179faef08524863e3f71) | `tailSamplingSpanProcessor` | landed | landed |  |
| opentelemetry-collector-contrib | [`489a35a76`](https://github.com/open-telemetry/opentelemetry-collector-contrib/commit/489a35a76d8825bf018892f6be11856cf7925d6a) | [`e03d5214d`](https://github.com/open-telemetry/opentelemetry-collector-contrib/commit/e03d5214d44ff17ff5200aa724965ca2a1033e91) | `NewIsRootSpanFactoryNew` | **kept off, by the check** | **kept off, by the check** | 1-2: PR 2 out: `broken-reference`; first: `NewIsRootSpanFactoryNew` was renamed or deleted by theirs, but ours added 3 uses of it that the merge kept (clashes with PR #1). Names the break: yes. names the renamed function at the three calls in the added test<br>2-1: PR 1 out: `broken-reference`; first: `NewIsRootSpanFactoryNew` was renamed or deleted by ours, but theirs added 3 uses of it that the merge kept (clashes with PR #2). Names the break: yes. names the renamed function at the three calls in the added test |
| opentelemetry-collector-contrib | [`b61bcf64b`](https://github.com/open-telemetry/opentelemetry-collector-contrib/commit/b61bcf64ba8378e0b2efc13bc4ddb6a592e7030f) | [`6a0b9159b`](https://github.com/open-telemetry/opentelemetry-collector-contrib/commit/6a0b9159b7f0e952903bd5cb9c427b2b4a56ef07) | `TraceData.Lock` | **kept off, by the check** | **kept off, by the check** | 1-2: PR 2 out: `broken-reference`; first: ours removed the embedded `sync.Mutex` of `TraceData`, but theirs uses `Lock`, `Unlock` on it, which the merge kept (clashes with PR #1). Names the break: yes. names the mutex the struct lost and the added calls of Lock and Unlock<br>2-1: PR 1 out: `broken-reference`; first: theirs removed the embedded `sync.Mutex` of `TraceData`, but ours uses `Lock`, `Unlock` on it, which the merge kept (clashes with PR #2). Names the break: yes. names the mutex the struct lost and the added calls of Lock and Unlock |
| opentelemetry-collector-contrib | [`c9e3f1ab8`](https://github.com/open-telemetry/opentelemetry-collector-contrib/commit/c9e3f1ab8cc431ca4c2970e188d8575706e43df9) | [`008704628`](https://github.com/open-telemetry/opentelemetry-collector-contrib/commit/0087046281afca6f7607703841fd8cecbc778dae) | `TLSSetting` | **kept off, by the check** | **kept off, by the check** | 1-2: PR 2 out: `broken-reference` x4; first: `TLSSetting` was renamed or deleted by ours, but theirs added 1 use of it that the merge kept (clashes with PR #1). Names the break: yes. names the renamed field at its use in the four added tests<br>2-1: PR 1 out: `broken-reference` x4; first: `TLSSetting` was renamed or deleted by theirs, but ours added 1 use of it that the merge kept (clashes with PR #2). Names the break: yes. names the renamed field at its use in the four added tests |
| opentelemetry-collector-contrib | [`b4ee7bee7`](https://github.com/open-telemetry/opentelemetry-collector-contrib/commit/b4ee7bee77c8fcbf36f6a92bd430ada982262fca) | [`20a49b7d9`](https://github.com/open-telemetry/opentelemetry-collector-contrib/commit/20a49b7d9a3771ddce731f375d5f6d60690cb722) | `MaxSizeItems` | landed | landed |  |
| temporal | [`78caedeb6`](https://github.com/temporalio/temporal/commit/78caedeb6caaa86a94609614f364c592a7036888) | [`d3f19af9c`](https://github.com/temporalio/temporal/commit/d3f19af9c1a50964fc61163335da28ec767a5e3f) | `uuid.New` | landed | landed |  |
| temporal | [`c9b66a5f8`](https://github.com/temporalio/temporal/commit/c9b66a5f8a64b939990bfbeee7e4c36eaa50f91c) | [`0526ccbe8`](https://github.com/temporalio/temporal/commit/0526ccbe85dd82f6018feb43350fbbe99ebf4c8b) | `UpdatedNodes` | landed | landed |  |
| temporal | [`fdbae5048`](https://github.com/temporalio/temporal/commit/fdbae504851673bbe9f00d8f253fde7e0ad950b4) | [`5ab79219a`](https://github.com/temporalio/temporal/commit/5ab79219a40dd2974767e104f57c78dfe7918354) | `err` | **kept off, by the check** | **kept off, by the check** | 1-2: PR 2 out, also without the other one: `both-edited` x4, `duplicate-definition`; first: line 188 of the merged file declares `err` with `:=`, but nothing on its left is new in that scope, which doesn't compile (clashes with PR #1). Names the break: yes. names the second err := in the test function, which declares nothing new<br>2-1: PR 1 out, also without the other one: `both-edited` x3, `duplicate-definition`; first: line 188 of the merged file declares `err` with `:=`, but nothing on its left is new in that scope, which doesn't compile (clashes with PR #2). Names the break: yes. names the second err := in the test function, which declares nothing new |
| temporal | [`ceb1cc107`](https://github.com/temporalio/temporal/commit/ceb1cc1071b1fd37f8a2cd8ef5ed3e4333245cc2) | [`adf694f82`](https://github.com/temporalio/temporal/commit/adf694f823cfedb05d78fb955df92f5ac9c5a48c) | `RegisterNamespace` | **kept off, by the check** | **kept off, by the check** | 1-2: PR 2 out: `arity-mismatch`; first: theirs changed `RegisterNamespace` to take 6 arguments, but ours added 2 calls with 5 arguments that the merge kept (clashes with PR #1). Names the break: yes. names the helper with the new parameter and the two added calls<br>2-1: PR 1 out: `arity-mismatch`; first: ours changed `RegisterNamespace` to take 6 arguments, but theirs added 2 calls with 5 arguments that the merge kept (clashes with PR #2). Names the break: yes. names the helper with the new parameter and the two added calls |
| temporal | [`281ae1fcf`](https://github.com/temporalio/temporal/commit/281ae1fcf103dd60364123660776f40cd0c3fcca) | [`ed67aadf6`](https://github.com/temporalio/temporal/commit/ed67aadf612b42d50347bb0bf3ec397229046984) | `OverrideDynamicConfig` | landed | landed |  |

## Every ejection of an ordinary pull request

| Repo | PR 1 | PR 2, as merged | Ejected | Finding | Verdict | Why |
|---|---|---|---|---|---|---|
| temporal | [`0a152c258`](https://github.com/temporalio/temporal/commit/0a152c25862fead2b69aeda76febd9411628685d) | [`633096acc`](https://github.com/temporalio/temporal/commit/633096acc15cbaeb6f4d450a191717ed3837afb0) | 2 | conflict in `chasm/context.go`, `chasm/context_mock.go`, `chasm/lib/nexusoperation/cancellation.go`, `chasm/lib/nexusoperation/config.go`, `chasm/lib/nexusoperation/frontend.go`, `chasm/lib/nexusoperation/fx.go`, `chasm/lib/nexusoperation/gen/nexusoperationpb/v1/operation.pb.go`, `chasm/lib/nexusoperation/gen/nexusoperationpb/v1/tasks.go-helpers.pb.go`, `chasm/lib/nexusoperation/gen/nexusoperationpb/v1/tasks.pb.go`, `chasm/lib/nexusoperation/library.go`, `chasm/lib/nexusoperation/operation.go`, `chasm/lib/nexusoperation/operation_executors.go`, `chasm/lib/nexusoperation/operation_statemachine.go`, `chasm/lib/nexusoperation/operation_statemachine_test.go`, `chasm/lib/nexusoperation/proto/v1/operation.proto`, `chasm/lib/nexusoperation/proto/v1/tasks.proto`, `chasm/lib/nexusoperation/workflow/commands.go`, `chasm/lib/nexusoperation/workflow/commands_test.go`, `chasm/lib/nexusoperation/workflow/fx.go`, `chasm/lib/workflow/workflow.go`, `chasm/node_backend_mock.go`, `chasm/tree.go`, `common/api/metadata.go`, `common/rpc/interceptor/redirection.go`, `components/nexusoperations/workflow/commands.go`, `components/nexusoperations/workflow/commands_test.go`, `go.mod`, `service/frontend/configs/quotas.go`, `service/frontend/configs/quotas_test.go`, `service/frontend/fx.go`, `service/frontend/workflow_handler.go`, `service/frontend/workflow_handler_test.go`, `service/history/api/respondworkflowtaskcompleted/api.go`, `service/history/api/respondworkflowtaskcompleted/workflow_task_completed_handler.go`, `service/history/api/respondworkflowtaskcompleted/workflow_task_completed_handler_test.go`, `service/history/history_engine.go`, `service/history/history_engine_factory.go`, `service/history/interfaces/shard_context.go`, `service/history/shard/context_factory.go`, `service/history/shard/context_impl.go`, `service/history/workflow/command_handler.go` | right | git itself leaves 43 files in conflict when this head is merged into main, so it could not land as it was; yonk rejects it for a conflict too, in 41 of those files |

## Surprises

| Surprise | Seen in | Filed as |
|---|---|---|
| Four wrong broken-reference findings next to the two right ones: disabled (a JSX attribute), name and slug (keys of other objects) count as uses of deleted things of the same name | real pair bf31670412, both orders | to file: Report no JSX attribute or key of another object as a use of a deleted name in bf31670412, where the fix of yonk-1lp83.36 did not help |
| Both PRs landed, but the tree depends on the order: in order 2-1 yonk puts a blank line of the import block one line lower than git does. No code differs, so it is not a false clean merge | real pair a1d8c7249e, order 2-1, tests/pause_workflow_execution_test.go | yonk-o7mk7 |
| Landing one pair took 484 seconds (434 in the first run), nearly all of it CPU time of yonk queue run itself: the queue checks each PR against main, and that check covers 7,712 files here | ordinary pair 86898f9111 (home-assistant/core) | yonk-1lp83.44 |

<!-- tables:end -->

## Follow-ups

- **New wrong rejections of ordinary pull requests: none.** The 4 of the first run land,
  and the one ordinary pull request still rejected conflicts in git as well.
- **Pairs kept off for the real break before that land now: none.** All 9 are still kept
  off. The 4 pairs that land now were never kept off for their break.

With neither, there is no smallest form to list. Other things the runs showed are under
Surprises.

## How it was done

1. **Real pairs.** Main starts at the commit just before the first change landed. PR 1
   is the first change, PR 2 the second, queued as 1-2 and again as 2-1. Each PR has the
   head it had on GitHub (`refs/pull/N/head`, or the second parent of a merge commit).
   52 of the 54 heads are of this kind. The backstage pair has no usable one: PR 1 is the
   commit that landed, PR 2 the second change replayed onto the starting point.
2. **Ordinary pairs.** The first 10 merges of each repo's `sample.json`, 100 in all.
   Two random merges of a repo can't share a starting point, because the branch of the
   later one often contains the earlier one. So each sample merge is paired with the
   commit it landed on: PR 1 is that commit, PR 2 the sample merge, and main starts just
   before both. They run in the order they landed.
3. **The queue.** `yonk queue run --strict-check --test-cmd true`, on a local branch of
   a partial clone. The queue checks out each candidate it would test, but `true` takes
   the place of the tests: nothing of a repo was built or run. So this shows what yonk
   catches by itself.
4. **The findings.** The queue's reason has only the first finding. `yonk check` was run
   again for every PR the check rejected, on main as it was at that moment, to list all
   of them, and on the main both PRs started from.
5. **Reading.** Every ejection was judged by hand in `queue-data/judgements.toml`.

## How to read the numbers

- **"For the real break"** needs three things: the other PR had landed first, the
  finding is not `both-edited`, and it names the break recorded in
  `data/verdicts.toml` (or the file that breaks is left in conflict). It is the rule
  the README uses for "flagged".
- **`--strict-check` lets a `both-edited` note pass** since yonk-1lp83.23, as `yonk check`
  does. In the first run it did not. That is why 4 ordinary pull requests and 4 broken
  pairs land now that did not then.
- **Rejected "without the other PR"** means that the finding was there already on the
  main both PRs started from. The other PR has no part in it. `queue.py` also counts a
  `both-edited` note there, though that no longer rejects a PR, so these words can be
  wrong: in `899a0fbdb6` the starting main has only such notes, and the finding that
  rejects the PR does need the other one.
- **The queue is not simply better than the check.** The totals show what the same yonk
  says without a queue, on the base the second PR really had. In `9222c8f8fc` it has a
  finding there that is missing here: it is about a third change, which landed between
  the two and is not queued. `899a0fbdb6`, which the first run rejected for `both-edited`
  with older changes on main before the check could name the break, is now caught by both.
- **An error is a run without a result.** It is never counted as landed or kept off.
- **One reader** judged every ejection, and main was not rebuilt.

## To repeat it

```bash
cargo build --release -p yonk
for repo in microsoft/vscode vercel/next.js backstage/backstage supabase/supabase \
    home-assistant/core apache/airflow mlflow/mlflow kubernetes/kubernetes \
    open-telemetry/opentelemetry-collector-contrib temporalio/temporal; do
  python3 -I bench/main-breaks/queue.py run --work /tmp/yonk-queue-bench --only "$repo" \
    --yonk target/release/yonk --yonk-commit "$(git rev-parse HEAD)"
done
python3 -I bench/main-breaks/queue.py report           # rebuild the tables, offline
python3 -I bench/main-breaks/queue.py report --check   # are they up to date?
python3 -m unittest discover -s bench/main-breaks
```

The runs here used yonk `b095838d43d4d5988a0a8195090879b6b1a3dede`; the first run, whose
numbers are quoted as the old ones, used `d303a45ec871cc8ad738fa84af7f76a3935eb3f6`. Each repo is cloned
without file contents, and the clone is deleted when its pairs are done. `run --retry`
keeps the good results of the same yonk and does only the rest. A run with other
ejections needs its own `queue-data/judgements.toml` before `report` works.
