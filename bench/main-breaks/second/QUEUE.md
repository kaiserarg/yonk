# Which of the merges that broke main does `yonk queue` keep off it? The second sample

[README.md](README.md) found 25 pairs of changes that were each fine alone and broke
main together, in ten other repos than the first sample, and ran `yonk check` on them.
Here each pair goes through `yonk queue` as two pull requests, in both orders, on the
last commit of main that had neither.

**Result: the queue keeps 11 of 25 broken pairs off main for the real break in the order
they landed, and 10 of 25 the other way round.**

| Order | Kept off for the real break | By the check | By a conflict | For something else | Landed | Error |
|---|--:|--:|--:|--:|--:|--:|
| As they landed | 11 of 25 | 7 | 4 | 0 | 14 | 0 |
| The other way round | 10 of 25 | 6 | 4 | 1 | 14 | 0 |

Of 200 ordinary pull requests, the queue wrongly rejects 2, both for a `broken-reference`:
`initialState` in `c057483212` (grafana) and `values` in `2ba080996b` (langfuse). Both
are rejected before anything landed, so the other pull request has no part in it. A
third rejection, `acaa281c54` (n8n), is right: git leaves the same files in conflict.

**The pair that depends on the order** is `de50c5a497` (grafana,
`alertmanagerCrypto.secrets`). In order 2-1, PR 2 is rejected before anything landed, for
a wrong finding about `expectedError`, so that does not count as kept off for the break.
In order 1-2 the same wrong finding is there, next to one that names the break.

**The two samples are kept apart and never added together.** The first one's result is in
[its own report](../QUEUE.md).

**This is no longer an untouched test.** Some checks were since written from this
sample's misses too. These are the pairs they were written from:

- **Now kept off, in both orders:** `authentication_test_utils` (ray),
  `enable_prompt_embeds` (vllm, the call of `_compare_sp`), `chat_completions::convert`
  (vllm) and `Store.GetFolders` (grafana).
- **Still landing, though there is a check for their kind:** `FormContext` (sentry), whose
  import goes through a path alias; `is_quantized_kv_cache` (vllm), whose old module has a
  `__getattr__`; and `rulestore.GroupDelta` (grafana), where yonk can't parse two test
  files that also use the name. [README.md](README.md#kinds-the-misses-have-in-common)
  has the details.

All runs used yonk `c76e7e264e2fafde7a7ff71ef38db51110efe8dc`.

<!-- tables:start (report.py writes this part) -->

## Real pairs: totals

| Order | Pairs | Kept off main for the real break | By the check | By a conflict | Kept off for something else | Both landed | Error |
|---|--:|--:|--:|--:|--:|--:|--:|
| As they landed (first, second) | 25 | 11/25 (44%) | 7 | 4 | 0 | 14 | 0 |
| The other way round (second, first) | 25 | 10/25 (40%) | 6 | 4 | 1 | 14 | 0 |

Kept off for the real break in both orders: 10. In one order only: 1.

The same yonk without a queue, `yonk check` on the base the second change really had: a finding other than `both-edited` in 7 pairs, the breaking file in conflict in 4, neither in 14, not run in 0.

## Ordinary pairs: totals

| Repo | Pairs | PRs queued | Pairs in error | Ejected by the check | Ejected by a conflict | Of all ejected: also without the other PR | Wrong, only `both-edited` | Wrong, other | Unclear |
|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| langfuse/langfuse | 10 | 20 | 0 | 1 | 0 | 1 | 0 | 1 | 0 |
| cline/cline | 10 | 20 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| getsentry/sentry | 10 | 20 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| grafana/grafana | 10 | 20 | 0 | 1 | 0 | 1 | 0 | 1 | 0 |
| microsoft/typescript-go | 10 | 20 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| n8n-io/n8n | 10 | 20 | 0 | 0 | 1 | 1 | 0 | 0 | 0 |
| vllm-project/vllm | 10 | 20 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| ray-project/ray | 10 | 20 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| pingcap/tidb | 10 | 20 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| istio/istio | 10 | 20 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| **All** | 100 | 200 | 0 | 2 | 1 | 3 | 0 | 2 | 0 |

Wrong ejections: **2 of 200 PRs**, in 2/100 (2%) of the pairs.

## Every real pair

| Repo | First (PR 1) | Second (PR 2) | What broke | Order 1-2 | Order 2-1 | Finding |
|---|---|---|---|---|---|---|
| sentry | [`8a4f150b2`](https://github.com/getsentry/sentry/commit/8a4f150b21bbd8980efeb04fa2b2a7c44154ceb9) | [`39382465c`](https://github.com/getsentry/sentry/commit/39382465cef631972b74cc696747615eb7ca5365) | `FormContext` | landed | landed |  |
| sentry | [`d70a53243`](https://github.com/getsentry/sentry/commit/d70a532434d78275acda9ca14c8d7e643fd2539b) | [`d098593b5`](https://github.com/getsentry/sentry/commit/d098593b5aa6465c462636a541111cfaf8351835) | `singleRunRerun.rerun` | landed | landed |  |
| sentry | [`9eb9a3a09`](https://github.com/getsentry/sentry/commit/9eb9a3a09d3bfd8dde2efaafa10d427f0e0feea8) | [`190b8a49b`](https://github.com/getsentry/sentry/commit/190b8a49ba7e60e8bc986646441837d22a04561f) | `explore.confidence.layer_toggled` | landed | landed |  |
| sentry | [`e8928422c`](https://github.com/getsentry/sentry/commit/e8928422c29b73f92da56252b42c5bda59e2d584) | [`b07d949f9`](https://github.com/getsentry/sentry/commit/b07d949f92896525f326a82ec184c92468130dfc) | `tags[score.ratio.lcp,number]` | landed | landed |  |
| sentry | [`e78d86d32`](https://github.com/getsentry/sentry/commit/e78d86d327c4ee19651478c92c1dc97bfb23d8d7) | [`7783aee2a`](https://github.com/getsentry/sentry/commit/7783aee2a80f5b0fe084147beccdbb36539ba876) | `profilingOnboarding` | **kept off, by a conflict** | **kept off, by a conflict** | 1-2: PR 2 out: conflict in `static/app/gettingStartedDocs/react-native/react-native.tsx`. Names the break: yes. yonk leaves the file that breaks in conflict where git merges it cleanly; each side added the same key to one object literal<br>2-1: PR 1 out: conflict in `static/app/gettingStartedDocs/react-native/react-native.tsx`. Names the break: yes. yonk leaves the file that breaks in conflict where git merges it cleanly; each side added the same key to one object literal |
| sentry | [`2de66e0ad`](https://github.com/getsentry/sentry/commit/2de66e0ad4493f6220355cc737bb241c8ef21367) | [`799092310`](https://github.com/getsentry/sentry/commit/79909231058cc709ec3d831cf932209b2cc092f9) | `theme.errorText` | landed | landed |  |
| sentry | [`c1b71531d`](https://github.com/getsentry/sentry/commit/c1b71531d1afb17f606f8f416b09ef67c3cb0a88) | [`95c6af2b6`](https://github.com/getsentry/sentry/commit/95c6af2b65c96aae0ac5c1506420949c98e0a66e) | `p50_if(span.duration,is_transaction,true)` | landed | landed |  |
| sentry | [`1ace6df9d`](https://github.com/getsentry/sentry/commit/1ace6df9d4838d7385e31a96b35457767fd7f4ac) | [`27785a282`](https://github.com/getsentry/sentry/commit/27785a282a9c2c233024103ff9f71f0561a5471a) | `random` | **kept off, by a conflict** | **kept off, by a conflict** | 1-2: PR 2 out: conflict in `src/sentry/hybridcloud/models/cacheversion.py`. Names the break: yes. yonk leaves the file that breaks in conflict where git merges it cleanly<br>2-1: PR 1 out: conflict in `src/sentry/hybridcloud/models/cacheversion.py`. Names the break: yes. yonk leaves the file that breaks in conflict where git merges it cleanly |
| sentry | [`25645758e`](https://github.com/getsentry/sentry/commit/25645758ecc6b67a91b27128c6c9b48d9ac957f6) | [`4ae9830bf`](https://github.com/getsentry/sentry/commit/4ae9830bfac0302366dbd28e9fcbcb3aeb414d3c) | `"value":[0,0]` | landed | landed |  |
| sentry | [`0449c6cfe`](https://github.com/getsentry/sentry/commit/0449c6cfeb684fb89cd33a13fc567f331393352e) | [`0210bfc1b`](https://github.com/getsentry/sentry/commit/0210bfc1ba405d89bf35a724fc0e5ba86fdb6ab6) | `store_trace_metrics` | **kept off, by the check** | **kept off, by the check** | 1-2: PR 2 out: `broken-reference`; first: `store_trace_metrics` was renamed or deleted by theirs, but ours added 1 use of it that the merge kept (clashes with PR #1). Names the break: yes. names the replaced helper at the added call<br>2-1: PR 1 out: `broken-reference`; first: `store_trace_metrics` was renamed or deleted by ours, but theirs added 1 use of it that the merge kept (clashes with PR #2). Names the break: yes. names the replaced helper at the added call |
| grafana | [`961211b21`](https://github.com/grafana/grafana/commit/961211b21a2e002e5863343b3042cc45b530e7cb) | [`40a9f7162`](https://github.com/grafana/grafana/commit/40a9f7162aafa59d659fcdea972f542ef3dee377) | `Store.GetFolders` | **kept off, by the check** | **kept off, by the check** | 1-2: PR 2 out: `both-edited`, `missing-field`; first: ours made `Store` an interface, but theirs added the method `(*Store).GetFolders`; Go allows no methods on an interface type (clashes with PR #1). Names the break: yes. names the type that became an interface and the method added to it; the both-edited one does not<br>2-1: PR 1 out: `both-edited`, `missing-field`; first: theirs made `Store` an interface, but ours added the method `(*Store).GetFolders`; Go allows no methods on an interface type (clashes with PR #2). Names the break: yes. names the type that became an interface and the method added to it; the both-edited one does not |
| grafana | [`41075c37e`](https://github.com/grafana/grafana/commit/41075c37e613f815513b21856a570fbfd5f7247b) | [`2d5451849`](https://github.com/grafana/grafana/commit/2d545184948c83372d8bd9dfedb6c1d7a43e1146) | `Build` | **kept off, by the check** | **kept off, by the check** | 1-2: PR 2 out: `arity-mismatch`, `both-edited`; first: ours changed `Build` to take 6 arguments, but theirs added 1 call with 5 arguments that the merge kept (clashes with PR #1). Names the break: yes. names the changed parameter count of the function and the added call; the both-edited one does not<br>2-1: PR 1 out: `arity-mismatch`, `both-edited`; first: theirs changed `Build` to take 6 arguments, but ours added 1 call with 5 arguments that the merge kept (clashes with PR #2). Names the break: yes. names the changed parameter count of the function and the added call; the both-edited one does not |
| grafana | [`d15e1ad8d`](https://github.com/grafana/grafana/commit/d15e1ad8d06b3092f358d7965122593d296fc3e1) | [`c93fd3ee9`](https://github.com/grafana/grafana/commit/c93fd3ee9eb652cc2afbc72f6c4ad341828ebe92) | `alertmanagerCrypto.secrets` | **kept off, by the check** | kept off, for something else | 1-2: PR 2 out, also without the other one: `both-edited` x2, `broken-reference`, `missing-field`; first: `expectedError` was renamed or deleted by ours, but theirs added 4 uses of it that the merge kept. Names the break: yes. the missing-field finding names the struct literals written for the removed field; the other one, expectedError, is wrong: the test has a field of that name in its own table<br>2-1: PR 2 out, also without the other one: `broken-reference`; first: `expectedError` was renamed or deleted by ours, but theirs added 4 uses of it that the merge kept. Names the break: no. nothing had landed yet. The only finding, expectedError, is wrong: the test has a field of that name in its own table, and an older change on main deleted another one |
| grafana | [`7e0f33dc5`](https://github.com/grafana/grafana/commit/7e0f33dc5320dbfc0510ff8c8c53f45fd338a835) | [`46c8a51c7`](https://github.com/grafana/grafana/commit/46c8a51c7fdc1fe294ff7857d377b69c948721d5) | `rulestore.GroupDelta` | landed | landed |  |
| grafana | [`f937dfdcc`](https://github.com/grafana/grafana/commit/f937dfdcc641308db9e18a5650b9d0a41ae887ae) | [`baecb5326`](https://github.com/grafana/grafana/commit/baecb53262dc6eaf7531aeb883ac680645c40b43) | `DashboardAPI.listDashboardHistory` | landed | landed |  |
| n8n | [`6717fb3ba`](https://github.com/n8n-io/n8n/commit/6717fb3ba1affe276ab5ca2a2e4d510a5e8194ba) | [`0fe2f4d1d`](https://github.com/n8n-io/n8n/commit/0fe2f4d1d01935a39343220a5faf89026ebb8498) | `workflowsStore.setWorkflowExecutionData` | landed | landed |  |
| vllm | [`bc5fdc1e6`](https://github.com/vllm-project/vllm/commit/bc5fdc1e6a718aec4b76b47b69ec5e7cb3c2412a) | [`0b272a6e0`](https://github.com/vllm-project/vllm/commit/0b272a6e01ab49274ce392dc1684d52143d5fd8e) | `enable_prompt_embeds` | **kept off, by the check** | **kept off, by the check** | 1-2: PR 2 out, also without the other one: `arity-mismatch`, `both-edited` x2; first: theirs added the required parameter `enable_prompt_embeds` to `_compare_sp`, but ours added a call without it (clashes with PR #1). Names the break: yes. names the new required parameter of the helper and the added call without it; the both-edited ones do not<br>2-1: PR 1 out: `arity-mismatch`, `both-edited`; first: ours added the required parameter `enable_prompt_embeds` to `_compare_sp`, but theirs added a call without it (clashes with PR #2). Names the break: yes. names the new required parameter of the helper and the added call without it; the both-edited ones do not |
| vllm | [`a76df87db`](https://github.com/vllm-project/vllm/commit/a76df87db89bb87213f60cff817d5789796ee158) | [`70052fb92`](https://github.com/vllm-project/vllm/commit/70052fb924fbd633580308562d43b9df838ddf6d) | `lookup` | landed | landed |  |
| vllm | [`dde9aca41`](https://github.com/vllm-project/vllm/commit/dde9aca41cd3ccceb1ffa902933b6678a09c83ce) | [`9499c949b`](https://github.com/vllm-project/vllm/commit/9499c949be17a8a10ac4176a33843e82469d2ff5) | `is_quantized_kv_cache` | landed | landed |  |
| vllm | [`69fdaffbc`](https://github.com/vllm-project/vllm/commit/69fdaffbcd8cb406a9750685370a831fe8978a0a) | [`dac9e9a64`](https://github.com/vllm-project/vllm/commit/dac9e9a6401103384aaef307970bcfb7ceec50b4) | `chat_completions::convert` | **kept off, by the check** | **kept off, by the check** | 1-2: PR 2 out: `broken-reference`; first: theirs made `mod convert` private, but ours added a use of `chat_completions::convert` from outside its parent module (clashes with PR #1). Names the break: yes. names the module that became private and the added path through it<br>2-1: PR 1 out, also without the other one: `both-edited`, `broken-reference`; first: ours made `mod convert` private, but theirs added a use of `chat_completions::convert` from outside its parent module (clashes with PR #2). Names the break: yes. names the module that became private and the added path through it |
| ray | [`9d37814ef`](https://github.com/ray-project/ray/commit/9d37814eff9750233143a3905bd8dddbc9302eda) | [`bbbe9ef08`](https://github.com/ray-project/ray/commit/bbbe9ef08a896d6512f750e8b6aaf489b0a77dd5) | `AddEventRequest` | **kept off, by a conflict** | **kept off, by a conflict** | 1-2: PR 2 out: conflict in `python/ray/dashboard/modules/aggregator/tests/test_aggregator_agent.py`. Names the break: yes. yonk leaves the file that breaks in conflict where git merges it cleanly<br>2-1: PR 1 out: conflict in `python/ray/dashboard/modules/aggregator/tests/test_aggregator_agent.py`. Names the break: yes. yonk leaves the file that breaks in conflict where git merges it cleanly |
| ray | [`9a3741e25`](https://github.com/ray-project/ray/commit/9a3741e250ff04b1e08d98c0ce65e9bb3000816b) | [`7cb74e845`](https://github.com/ray-project/ray/commit/7cb74e845b0a8edebed8d7e5d0c441474eab1a6e) | `StatsManager._stats_actor` | **kept off, by a conflict** | **kept off, by a conflict** | 1-2: PR 2 out: conflict in `python/ray/data/_internal/stats.py`. Names the break: yes. yonk leaves the file that breaks in conflict where git merges it cleanly<br>2-1: PR 1 out: conflict in `python/ray/data/_internal/stats.py`. Names the break: yes. yonk leaves the file that breaks in conflict where git merges it cleanly |
| ray | [`3d29c4ccc`](https://github.com/ray-project/ray/commit/3d29c4ccc9182c44d3cfab08fb561cb7db74eea8) | [`bf595e32d`](https://github.com/ray-project/ray/commit/bf595e32d049503f5c1931c5b477647a06d191c2) | `ray.tests.authentication_test_utils` | **kept off, by the check** | **kept off, by the check** | 1-2: PR 2 out: `broken-reference`; first: theirs moved `authentication_test_utils` out of `ray.tests`, but ours added an import of it from there (clashes with PR #1). Names the break: yes. names the moved module and the added import of it from the old place<br>2-1: PR 1 out: `broken-reference`; first: ours moved `authentication_test_utils` out of `ray.tests`, but theirs added an import of it from there (clashes with PR #2). Names the break: yes. names the moved module and the added import of it from the old place |
| ray | [`75e6bbe0c`](https://github.com/ray-project/ray/commit/75e6bbe0c4743e09ba3581b47c87bebe9a402dcf) | [`61df0c350`](https://github.com/ray-project/ray/commit/61df0c350723183a0d5f01f5776a9a61a9a34eb9) | `RayDriverJobExecutionEvent` | landed | landed |  |
| ray | [`9ffdd7610`](https://github.com/ray-project/ray/commit/9ffdd7610ca03390fac42ae4ef9efce2717bd00e) | [`3663299f5`](https://github.com/ray-project/ray/commit/3663299f540d578a725f3a3a8abb3630af338b40) | `Panel.id` | landed | landed |  |

## Every ejection of an ordinary pull request

| Repo | PR 1 | PR 2, as merged | Ejected | Finding | Verdict | Why |
|---|---|---|---|---|---|---|
| langfuse | [`21fb09d79`](https://github.com/langfuse/langfuse/commit/21fb09d7910cbd6776417701eda06db809a1bcd5) | [`2ba080996`](https://github.com/langfuse/langfuse/commit/2ba080996b359a2c0aae98bde334b5c8c3e2f1e6) | 2 | `broken-reference`; first: `values` was renamed or deleted by ours, but theirs added 8 uses of it that the merge kept | wrong | main deleted a story file whose interface has a member values; the added test reads values from an object type it declares itself, so nothing is broken. The false alarm second/README.md describes |
| grafana | [`54ee507e8`](https://github.com/grafana/grafana/commit/54ee507e836d84cc5621585df0ece65ec2ce5c62) | [`c05748321`](https://github.com/grafana/grafana/commit/c0574832126357dd554b14f1d0120b717edaec2e) | 2 | `broken-reference`; first: `initialState` was renamed or deleted by ours, but theirs added 10 uses of it that the merge kept | wrong | an older change on main deleted a file with a top-level initialState; the ten uses in the added tests are of local constants of that name, so nothing is broken. The false alarm second/README.md describes |
| n8n | [`37c160eec`](https://github.com/n8n-io/n8n/commit/37c160eec08b976f153918f3df9871ebb71896de) | [`acaa281c5`](https://github.com/n8n-io/n8n/commit/acaa281c5461757ae703d359be6fd978885c027b) | 2 | conflict in `packages/frontend/editor-ui/src/app/views/NodeView.test.ts`, `packages/frontend/editor-ui/src/app/views/NodeView.vue` | right | git itself leaves the same 2 files in conflict when this head is merged into main, so it could not land as it was: the branch was stacked on the pull request that landed just before it |

## Surprises

| Surprise | Seen in | Filed as |
|---|---|---|
| Both PRs landed, but the tree is not git's: the pull request moves the dependency ai-sdk/openai to the top of its list in package.json, and yonk leaves it where main has it. No key or value differs, so it is not a false clean merge | ordinary pair 7997b7212b (langfuse/langfuse), packages/shared/package.json | to file: Keep a move of a key inside package.json that only one side made, as in langfuse 7997b7212b |

<!-- tables:end -->

## How it was done

The method and the code are those of the [first sample](../QUEUE.md#how-it-was-done);
`queue.py --sample` points them at this directory.

1. **Real pairs.** Main starts at the commit just before the first change landed. PR 1 is
   the first change, PR 2 the second, queued as 1-2 and again as 2-1. All 50 heads are the
   ones the pull requests had on GitHub.
2. **Ordinary pairs.** The first 10 merges of each repo's `sample.json`, 100 in all. PR 1
   is the commit the merge landed on, PR 2 the merge itself, in the order they landed.
3. **The queue.** `yonk queue run --strict-check --test-cmd true`. `true` takes the place
   of the tests: no repo's code was built or run.
4. **Reading.** One reader judged every ejection by hand, in `queue-data/judgements.toml`.

## How to read the numbers

- **"For the real break"** needs three things: the other PR had landed first, the finding
  is not `both-edited`, and it names the break recorded in `data/verdicts.toml` (or the
  file that breaks is left in conflict).
- **"Also without the other one"** means that yonk already reports something about the PR
  on the main both started from. In `efd0e7789d` and `2c9c07c85e` (vllm) that is only a
  `both-edited` note, which does not reject a PR; the finding that does needs the other PR.
- **An error is a run without a result.** It is never counted as landed or kept off. There
  are none here.

## To repeat it

```bash
cargo build --release -p yonk
for repo in langfuse/langfuse cline/cline getsentry/sentry grafana/grafana \
    microsoft/typescript-go n8n-io/n8n vllm-project/vllm ray-project/ray \
    pingcap/tidb istio/istio; do
  python3 -I bench/main-breaks/queue.py run --sample bench/main-breaks/second \
    --work /tmp/yonk-queue-bench --only "$repo" --yonk target/release/yonk \
    --yonk-commit "$(git rev-parse HEAD)"
done
python3 -I bench/main-breaks/queue.py report --sample bench/main-breaks/second           # rebuild the tables, offline
python3 -I bench/main-breaks/queue.py report --check --sample bench/main-breaks/second   # are they up to date?
```

A run with other ejections needs its own `queue-data/judgements.toml` before `report`
works.
