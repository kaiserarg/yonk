# The 39 conflicts Yonk leaves in grafana

The benchmark run `bench/runs/agent-prs-19-full-c` left 39 files of grafana/grafana in conflict with Yonk: 34 in 14 pairs of PRs and 5 in 2 landed PRs. This page says for each file whether one result keeps both edits, what stops Yonk, and which rule would clear it. It has the form of [UNSOLVED_THREE_REPOS.md](UNSOLVED_THREE_REPOS.md) and uses its letters.

**29 of the 39 have one right answer, and 10 must stay conflicts.**

- **The largest group is feature flags: 14 files.** They are `registry.go` (4 merges) and files generated from it. 13 have one right answer, and 10 of those can be merged from the text.
- **weave and Mergiraf are right on all four `registry.go`.** See [below](#registry).
- **`yonk resolve` already settles 5 files** from branch history, with the right result. The merge driver must keep leaving them.
- **No wrong clean merge by Yonk was found**, so there is no P0. Yonk 11bca26 (private main) leaves all 39 in conflict, in both side orders. Its clean results in other files of these merges were not read again.
- **Mergiraf has two wrong clean merges** in these files, and git has one. They are listed [below](#must-not-copy).

## Totals

| Kind | What it is | Files | Verdict | What next |
|---|---|--:|---|---|
| A1 | Each side adds a different named item to one list, type or object | 13 | one answer | drafts [1](#draft-1) to [7](#draft-7) |
| H1 | One branch already held the other side's text and moved on | 8 | one answer | `yonk resolve` settles 5 today; [draft 9](#draft-9) for the other 3 |
| G1 | Generated file: only its generator knows the answer | 5 | one answer | [draft 8](#draft-8) for the 3 CSV files; the 2 `wire_gen.go` need nothing |
| N1 | Yonk has the rule, but not for this file name | 1 | one answer | [draft 10](#draft-10) |
| M2 | One side renames a type and its method, the other edits the method | 1 | one answer | [draft 11](#draft-11) |
| W3 | Different sentences of one paragraph | 1 | one answer | [draft 12](#draft-12) |
| R5 | Both sides rewrote the same code | 3 | leave it | - |
| R7 | Both sides added the same thing in two ways | 3 | leave it | - |
| R8 | Both additions stay, but their order is a choice | 2 | leave it | - |
| R4 | Both sides reworded the same text | 1 | leave it | - |
| R6 | One side deleted code that the other side uses | 1 | leave it | - |
| all | | 39 | | |

M2, N1 and R8 are new letters.

<a id="registry"></a>
## `registry.go`: the rivals are right

`pkg/services/featuremgmt/registry.go` holds one Go list, `standardFeatureFlags`, with about 360 to 400 flags. In def47dd614, de628be19a, 37e0497df8 and 0f9401de3a each side adds its own flags at the same place. Earlier runs had already marked both rivals' results right by hand. This was checked again here without using their verdicts:

- The result that keeps both additions was built from the three versions, in both orders.
- All 8 recorded rival results have the hash of one of the two. Mergiraf always puts ours first. weave puts theirs first in def47dd614 and 0f9401de3a.
- In all four merges the result has every flag that should be there, once. `gofmt` changes nothing.

The order of the flags has no effect at runtime, because they are looked up by name. It does set the order in most generated files.

### The generated files and their command

`make gen-feature-toggles` writes all of these from `registry.go`. It runs `go test ./pkg/services/featuremgmt/...` twice, because the first run writes the files and fails.

| File | Order | Is keeping both additions what the generator writes? |
|---|---|---|
| `toggles_gen.csv` | as in `registry.go` | names and order match, if both files put the same side first |
| `openfeature-types.gen.d.ts`, `featureToggles.gen.ts` | as in `registry.go` | names and order match, if both files put the same side first |
| `openfeature.gen.ts`, `toggles_gen.json` | sorted by flag name | names match; the order only when the merge sorts too |

This compares flag names with the generator's source. The generator itself was not run.

**Merge `toggles_gen.json` before running the command.** It is also an input: the creation date of a flag is kept only there. Taking one side and regenerating gives the other side's flag today's date, in the JSON and in the CSV.

For `wire_gen.go` the command is `make gen-go`, after `wireset.go` and `background_services.go` are merged.

## How each file was judged

- The 16 merges were rebuilt with `agent_pairs_replay.py prepare` and the run's `corpus.toml`. No commit was missing, and every merge base matched. "Ours" and "theirs" are the first and second parent.
- Base, ours and theirs of every conflict were read. A file gets the verdict of its hardest conflict.
- Every merge was replayed with `git merge` and Yonk as the driver, in both side orders.
- **What people did is known.** Both PRs of all 14 pairs landed later, so the file at the later landing shows their choice. It is evidence, not proof, since main had moved on by then. The other 2 merges are landed PRs.
- Causes were tested on the real versions, by changing only the suspected cause and merging again in both orders.
- All branches were searched for a commit that holds the other side's exact file (kind H1).
- No merged result was compiled.

## What stops Yonk

| Files | Cause | Test |
|---|---|---|
| `registry.go` (4) | Three things. No rule reads a Go list: `object_keys.rs` refuses slices, and `keyed_list_items.rs` is for TypeScript and JavaScript. Comments stand between entries. Ours also edits or removes other flags. | Written as a Go map, without those comments and with only the two additions, three of the four merge clean. The fourth (de628be19a) does so when cut to its first 40 flags. As a list, or with ours' other edits, they conflict. |
| `openfeature-types.gen.d.ts` (3) | No rule reads the members of a union type. | Written as an array with only the two additions, the two that add at the end merge clean. The one in the middle (def47dd614) still conflicts, as `list_append.rs` only takes the end. |
| `featureToggles.gen.ts` | The member name `['alerting.rulesAPIV2']` is computed. | With a plain name it merges clean. |
| `openfeature.gen.ts` | `object_keys.rs` refuses comments between keys. | Without the comments in the object it merges clean. |
| `toggles_gen.json` (37e0497df8) | `json.rs` looks for `name` at the top of an item, but here it is `metadata.name`. It also refuses when a side edits another item. | With `name` moved up and only the two additions, it merges clean. Either change alone is not enough. |
| `setup.ts` | The list is an argument inside a function, and `keyed_list_items.rs` only reads top-level constants. | As a top-level constant it merges clean. |
| `wireset.go` (2) | No rule reads the arguments of a Go call. | With theirs' line one entry lower it merges clean, so only the shared place is in the way. |
| `go.work.sum` | `structured/mod.rs` knows `go.sum` only. | Under the name `go.sum` it merges clean, the same in both orders, with every line of both sides. |
| `driver.go` | Two things together: theirs renames the type `jobDriver`, and adds two statements between the places ours edits. Yonk then reads the method as deleted. | Without the type rename, or without the two statements, it merges clean. Undoing the method rename does not help. |
| `defaults.ini` | `.ini` has no rule, and the changed sentences are neighbours. | As one line of Markdown it still conflicts: `markdown_sentences.rs` refuses neighbours. |
| `toggles_gen.csv` (3) | `.csv` has no rule. | Not tested further, since the generator writes the file. |
| `RestrictedGrafanaApisProvider.tsx` | `yonk resolve` finds the match, but its guard against chance refuses: the file is in the base, and other files in the merge do not match. | From its message. |
| `Logs.tsx` (2) | `yonk resolve` compares whole files, and main had changed other parts of this one. | Theirs' history holds ours' text of each conflict. |

## Ticket drafts

Beads was not available where this page was written, so these are drafts for the orchestrator to file. Each has parent `yonk-cw5k9` and `metadata.track` = `conflicts`. Existing tickets could not be read, so check for one first. Acceptance for each: replay the files in both side orders, read each clean result, and test every "must stay a conflict" case.

**Drafts 1, 2 and 3 need `merge.rs`**, to call a new module in `unit_rules`. Draft 11 may need it. The others do not.

<a id="draft-1"></a>
### 1: [P1] Go: keep both when each side adds a different named struct to one list

- **Files:** the 4 `registry.go`.
- **Rule:** In a top-level list of struct literals where every entry has its own string `Name`, keep the entries both sides add at one place, ours first. Merge the rest of the list as today, so other edits do not block it. Comments stay with the entry below them, or at the end of the list.
- **Must stay a conflict:** The same `Name` added on both sides, at any two places. An entry one side changes and the other changes or removes. Entries without a `Name`, or with one that is not a plain string. Entries with an index, or with a field such as `Order` or `Priority`. A list where the place itself is a rule, as far as the file shows it.
- **Touches:** new `crates/yonk-core/src/merge/go_list_items.rs`, `crates/yonk-core/src/merge.rs`, tests.
- **Notes:** This also decides the order in the generated files, so always put ours first.

<a id="draft-2"></a>
### 2: [P2] Go: keep both when each side adds a provider to `wire.NewSet(...)`

- **Files:** the 2 `wireset.go`.
- **Rule:** The arguments of `wire.NewSet` are a set. Keep both new ones, ours first, when each is a plain name such as `pkg.ProvideX`.
- **Must stay a conflict:** Any other function, since arguments go by position. A `NewSet` that is not from `github.com/google/wire`. The same provider on both sides. One a side removes. A `wire.Bind`, `wire.Struct` or `wire.Value` on either side.
- **Touches:** new `crates/yonk-core/src/merge/go_wire_set.rs`, `crates/yonk-core/src/merge.rs`, tests.

<a id="draft-3"></a>
### 3: [P2] TypeScript: merge the members of a union of string literals as a set

- **Files:** the 3 `openfeature-types.gen.d.ts`.
- **Rule:** When every member is a string literal, the order has no meaning. Keep each member a side adds, ours first, and drop each one a side removes. Put the `;` after the last member, and keep the layout of one member per line.
- **Must stay a conflict:** A union with any other member. A name one side renames and the other removes. A comment between members.
- **Touches:** new `crates/yonk-core/src/merge/union_members.rs`, `crates/yonk-core/src/merge.rs`, tests.

<a id="draft-4"></a>
### 4: [P3] TypeScript: read an interface member with a computed string name

- **Files:** `featureToggles.gen.ts` (de628be19a).
- **Rule:** Give `['a.b']?: T` the member name `a.b`, so that it is matched like any other member.
- **Must stay a conflict:** `['a']` on one side and `a` or `'a'` on the other with another type. A computed name that is not a plain string (`[KEY]`, `[Symbol.iterator]`).
- **Touches:** `crates/yonk-core/src/parse/ecma.rs`, tests.
- **Notes:** The quoted name `'alerting.rulesAPIV2'` conflicts here too, so cover both.

<a id="draft-5"></a>
### 5: [P2] TypeScript: allow comments between the keys of an object

- **Files:** `openfeature.gen.ts` (37e0497df8).
- **Rule:** In `object_keys.rs`, let a comment directly above a key belong to that key. When the keys around the place are sorted in all three versions, put the new ones in sorted order.
- **Must stay a conflict:** A comment set off by blank lines, which may be a heading. A comment both sides change. The same key with different values.
- **Touches:** `crates/yonk-core/src/merge/object_keys.rs`, tests.

<a id="draft-6"></a>
### 6: [P2] JSON: tell list items apart by `metadata.name`, also when another item is edited

- **Files:** `toggles_gen.json` (37e0497df8).
- **Rule:** In `keep_both_added`, accept `metadata.name` as the key, the Kubernetes form. Let one side edit or remove an item that the other side leaves alone. Keep the list sorted if it was sorted in all three versions.
- **Must stay a conflict:** Both sides adding one name, as in 514156d166. An item one side edits and the other edits or removes. Items of different `kind` or `namespace` with one name.
- **Touches:** `crates/yonk-core/src/structured/json.rs`, tests.

<a id="draft-7"></a>
### 7: [P3] TypeScript: keep both new objects in a list that is an argument inside a function

- **Files:** `setup.ts` (a2ea981b13).
- **Rule:** Let `keyed_list_items.rs` read a list inside a call in a function, when every object has its own `id`. An `id` may be a member of a constant, such as `Components.FormV1`.
- **Must stay a conflict:** The same `id` on both sides. An `id` that is a call or a variable. A list with a spread or a condition. Lists shown on screen in list order, when an entry has a position or order key.
- **Touches:** `crates/yonk-core/src/merge/keyed_list_items.rs`, tests.

<a id="draft-8"></a>
### 8: [P2] Say "regenerate this file" for generated files without Go's header

- **Files:** the 3 `toggles_gen.csv`. The other generated flag files get the same message when they conflict.
- **Rule:** Also count a file as generated when `.gitattributes` marks it `linguist-generated`, or when its header says `auto generated` and `DO NOT EDIT`. grafana marks `*_gen.csv`, `*_gen.json` and `*.gen.ts`. Name the command only when the repository's Yonk config gives it.
- **Must stay a conflict:** All of them, until the generator has run. Do not tell anyone to regenerate while a source is in conflict. Here `toggles_gen.json` is a source of the CSV.
- **Touches:** `crates/yonk/src/generated.rs`, `crates/yonk/src/why_cmd.rs`, `crates/yonk/src/merge_cmd.rs`, tests.

<a id="draft-9"></a>
### 9: [P2] `yonk resolve`: use branch history for one conflict, not only for a whole file

- **Files:** the 2 `Logs.tsx`, and `RestrictedGrafanaApisProvider.tsx` (def47dd614).
- **Rule:** Two parts. (1) When a commit of one branch held the other side's exact text of every conflict in the file, at the same place, take the later side for those conflicts and the normal merge for the rest. (2) For a whole-file match, also accept as proof that another conflicted file, new in this merge, matches the same way at the same commit. In def47dd614 all three files match at b893d24d35.
- **Must stay a conflict:** In the merge driver, always, since it sees no history. Text that matches in only some of the conflicts. A match of only a few common lines. Matches in both directions.
- **Touches:** `crates/yonk/src/absorbed.rs`, `crates/yonk/src/resolve.rs`, `crates/yonk/tests/later_side.rs`.
- **Notes:** For both `Logs.tsx`, theirs' text in the conflicts gives the landed file byte for byte.

<a id="draft-10"></a>
### 10: [P1] Merge `go.work.sum` with the rule for `go.sum`

- **Files:** `go.work.sum` (8e564fa118).
- **Rule:** Send `go.work.sum` to `go_sum.rs`, and add it to the patterns that `yonk setup` writes.
- **Must stay a conflict:** One module version with two hashes, as today.
- **Touches:** `crates/yonk-core/src/structured/mod.rs`, `crates/yonk/src/setup.rs` (its test lists the patterns), tests.
- **Notes:** The smallest of these. `go.work.sum` can hold lines that are no longer needed; that does no harm.

<a id="draft-11"></a>
### 11: [P2] Go: follow a method whose receiver type was renamed

- **Files:** `driver.go` (07986fdf4f).
- **Rule:** When one side renames a type and all its methods move with it, treat each method as the same one, and merge its body as if nothing had been renamed.
- **Must stay a conflict:** An old type that still exists next to the new one. A method that has no clear partner. New code of the other side that uses the old type or method name. Both sides editing the same statement.
- **Touches:** `crates/yonk-core/src/matching.rs`, `crates/yonk-core/src/merge/moved.rs`, perhaps `crates/yonk-core/src/merge.rs`, tests.
- **Notes:** Here Yonk adds a conflict that git does not have. The exact line that drops the match was not traced; start at `unpair_out_of_deleted` and `moved_edit`.

<a id="draft-12"></a>
### 12: [P3] Merge a wrapped comment sentence by sentence

- **Files:** `defaults.ini` (7c54d4f185).
- **Rule:** In a block of `#` comment lines, join the lines and merge by sentence. When one side rewords a sentence and the other adds a new one next to it, keep both and wrap again.
- **Must stay a conflict:** One sentence reworded on both sides, as in `dependencies.go`. Commented-out settings (`# key = value`). Lists and tables in comments. Any setting line.
- **Touches:** new `crates/yonk-core/src/structured/hash_comments.rs`, `crates/yonk-core/src/structured/mod.rs`, tests.
- **Notes:** One file, and the riskiest text rule here: two neighbouring sentences can contradict each other. Build it last, or not at all.

<a id="must-not-copy"></a>
## What must stay a conflict

**The 10 files under R4 to R8.** A new rule must also not repeat these clean results, which are wrong:

| File | Who | What is wrong |
|---|---|---|
| `useGetResourceRepositoryView.ts` (9fd8f4c91a) | git, Mergiraf | uses `AnnoKeyManagerKind` and `ManagerKind` without importing them |
| `toggles_gen.json` (514156d166) | Mergiraf | lists `flameGraph.tableNg` twice, with two time stamps |

Mergiraf 0.20.0 was run again for both. weave was not installed; what is said about it comes from the recorded runs.

`git merge-file --union` is no shortcut for the lists either. It drops the `},` and `{` lines that both additions share, and joins two flags into one.

## Every file

"Both side orders" is ours into theirs' place and the reverse, with Yonk 11bca26.

<a id="files-a1"></a>
### A1: Each side adds a different named item to one list, type or object

13 files. Verdict: one answer.

| Merge | File | Both side orders | Ours | Theirs | Verdict | Draft | Note |
|---|---|---|---|---|---|---|---|
| def47dd614 | `pkg/services/featuremgmt/registry.go` | conflict, conflict | adds the flag `grafana.savedDashboardViews` | adds the flag `grafana.dashboardComposer` at the same place | one answer | [1](#draft-1) | ours also edits and removes other flags. Landed with both, theirs first |
| de628be19a | `pkg/services/featuremgmt/registry.go` | conflict, conflict | adds `alerting.rulesAPIV2` at the end of the list | adds `meticulousAIRecorder` there | one answer | [1](#draft-1) | a comment follows the place. Ours also removes a flag. Theirs' flag was renamed before it landed |
| 37e0497df8 | `pkg/services/featuremgmt/registry.go` | conflict, conflict | adds four flags at the end | adds `grafana.panelActionsPopover` there | one answer | [1](#draft-1) | ours also edits and removes other flags. Landed with all five |
| 0f9401de3a | `pkg/services/featuremgmt/registry.go` | conflict, conflict | adds `grafana.multiTenantNavTree` at the end | adds `dashboardGenerationWizard` there | one answer | [1](#draft-1) | ours also adds and removes other flags |
| def47dd614 | `packages/grafana-runtime/src/internal/openFeature/openfeature-types.gen.d.ts` | conflict, conflict | adds one name in the middle of a union type, and two elsewhere | adds another name at the same place | one answer | [3](#draft-3) | generated from `registry.go` |
| 37e0497df8 | `packages/grafana-runtime/src/internal/openFeature/openfeature-types.gen.d.ts` | conflict, conflict | adds four names at the end of the union | adds one there | one answer | [3](#draft-3) | generated. The old last line loses its `;` on both sides |
| 914b50a2f1 | `packages/grafana-runtime/src/internal/openFeature/openfeature-types.gen.d.ts` | conflict, conflict | adds three names at the end of the union | adds one there | one answer | [3](#draft-3) | generated, as in 37e0497df8 |
| de628be19a | `packages/grafana-data/src/types/featureToggles.gen.ts` | conflict, conflict | adds the member `['alerting.rulesAPIV2']` at the end of an interface | adds `meticulousAIRecorder` there | one answer | [4](#draft-4) | generated. weave's result was checked right |
| 37e0497df8 | `packages/grafana-runtime/src/internal/openFeature/openfeature.gen.ts` | conflict, conflict | adds a key to the object `FlagKeys`, and its hook | adds another key and hook at the same places | one answer | [5](#draft-5) | generated, sorted by flag name. Yonk already merges the hooks; only the object conflicts |
| 37e0497df8 | `pkg/services/featuremgmt/toggles_gen.json` | conflict, conflict | adds the flag object `grafana.otelLogDetails` to a JSON list, and edits other items | adds `grafana.panelActionsPopover` at the same place | one answer | [6](#draft-6) | generated, sorted by name |
| a2ea981b13 | `public/app/features/plugins/extensions/registry/setup.ts` | conflict, conflict | adds the exposed component `AddToNotebookFormV1` | adds `FolderPermissionsV1` at the same place | one answer | [7](#draft-7) | a list inside a call in a function. Landed with both |
| f985c864c4 | `pkg/registry/apis/wireset.go` | conflict, conflict | adds `ProvideJobQueueService` to `wire.NewSet(...)` | adds `ProvideRepositoryControllerService` there | one answer | [2](#draft-2) | landed with both, theirs first |
| bea8d84fbd | `pkg/registry/apis/wireset.go` | conflict, conflict | adds `ProvideJobCleanupService` | adds `ProvideInformerMetrics` there | one answer | [2](#draft-2) | landed with both, ours first |

<a id="files-h1"></a>
### H1: One branch already held the other side's text and moved on

8 files. Verdict: one answer.

| Merge | File | Both side orders | Ours | Theirs | Verdict | Draft | Note |
|---|---|---|---|---|---|---|---|
| def47dd614 | `public/app/features/plugins/components/restrictedGrafanaApis/RestrictedGrafanaApisProvider.test.tsx` | conflict, conflict | adds the file | holds ours' file in its history (b893d24d35), then adds Composer tests | one answer | - | `yonk resolve` takes theirs, which is what landed |
| def47dd614 | `public/app/features/plugins/components/restrictedGrafanaApis/restrictedGrafanaApis.ts` | conflict, conflict | adds the file | holds ours' file in its history, then adds Composer | one answer | - | `yonk resolve` takes theirs. What landed differs in 3 comment lines |
| def47dd614 | `public/app/features/plugins/components/restrictedGrafanaApis/RestrictedGrafanaApisProvider.tsx` | conflict, conflict | moves the list of APIs to another file | holds ours' file in its history, then adds Composer | one answer | [9](#draft-9) | `yonk resolve` refuses. Theirs is what landed |
| f25f78ec7b | `public/app/features/explore/Logs/AdaptiveLogsIncludeDroppedLogs.tsx` | conflict, conflict | adds the file | holds ours' file in its history, then exports two types | one answer | - | `yonk resolve` takes theirs, which is what landed |
| df66834304 | `public/app/features/explore/Logs/AdaptiveLogsIncludeDroppedLogs.test.tsx` | conflict, conflict | adds the file | holds ours' file in its history, then adds tests | one answer | - | `yonk resolve` takes theirs, which is what landed. weave merges it to the same bytes |
| df66834304 | `public/app/features/explore/Logs/AdaptiveLogsIncludeDroppedLogs.tsx` | conflict, conflict | adds the file | holds ours' file in its history, then adds a hook and a check | one answer | - | `yonk resolve` takes theirs, which is what landed |
| f25f78ec7b | `public/app/features/explore/Logs/Logs.tsx` | conflict, conflict | adds an import and an element | adds the same, with one more name and one more prop | one answer | [9](#draft-9) | theirs' history holds ours' text of both conflicts, but never the whole file. Theirs' text gives what landed |
| df66834304 | `public/app/features/explore/Logs/Logs.tsx` | conflict, conflict | adds an import and an element | adds the same, with one more name and one more prop | one answer | [9](#draft-9) | as in f25f78ec7b |

<a id="files-g1"></a>
### G1: Generated file: only its generator knows the answer

5 files. Verdict: one answer.

| Merge | File | Both side orders | Ours | Theirs | Verdict | Draft | Note |
|---|---|---|---|---|---|---|---|
| def47dd614 | `pkg/services/featuremgmt/toggles_gen.csv` | conflict, conflict | adds a row for its flag | adds a row at the same place | one answer | [8](#draft-8) | `make gen-feature-toggles` |
| 37e0497df8 | `pkg/services/featuremgmt/toggles_gen.csv` | conflict, conflict | adds four rows at the end | adds one there | one answer | [8](#draft-8) | `make gen-feature-toggles` |
| 0f9401de3a | `pkg/services/featuremgmt/toggles_gen.csv` | conflict, conflict | adds a row at the end | adds one there | one answer | [8](#draft-8) | `make gen-feature-toggles` |
| f985c864c4 | `pkg/server/bootstrap/wire/wire_gen.go` | conflict, conflict | adds the call that builds the job queue service, and passes it on | does the same for the repository controller | one answer | - | `make gen-go`. Yonk's message already says to regenerate |
| bea8d84fbd | `pkg/server/bootstrap/wire/wire_gen.go` | conflict, conflict | adds the job cleanup service | gives the calls just above it more arguments | one answer | - | `make gen-go`, as above |

<a id="files-n1"></a>
### N1: Yonk has the rule, but not for this file name

1 file. Verdict: one answer.

| Merge | File | Both side orders | Ours | Theirs | Verdict | Draft | Note |
|---|---|---|---|---|---|---|---|
| 8e564fa118 | `go.work.sum` | conflict, conflict | adds sum lines for one set of modules | adds lines for other modules | one answer | [10](#draft-10) | no module version has two hashes |

<a id="files-m2"></a>
### M2: One side renames a type and its method, the other edits the method

1 file. Verdict: one answer.

| Merge | File | Both side orders | Ours | Theirs | Verdict | Draft | Note |
|---|---|---|---|---|---|---|---|
| 07986fdf4f | `pkg/registry/apis/provisioning/jobs/driver.go` | conflict, conflict | rewrites the logging in `claimAndProcessOneJob` | renames the type and that method, and edits the method elsewhere | one answer | [11](#draft-11) | only Yonk and weave conflict; git merges it. Git's result is what landed, byte for byte |

<a id="files-w3"></a>
### W3: Different sentences of one paragraph

1 file. Verdict: one answer.

| Merge | File | Both side orders | Ours | Theirs | Verdict | Draft | Note |
|---|---|---|---|---|---|---|---|
| 7c54d4f185 | `conf/defaults.ini` | conflict, conflict | rewords the last sentence of a comment | adds a sentence before it and re-wraps the lines | one answer | [12](#draft-12) | the comment that landed has theirs' new sentence and ours' reworded one |

<a id="files-r5"></a>
### R5: Both sides rewrote the same code

3 files. Verdict: leave it.

| Merge | File | Both side orders | Ours | Theirs | Verdict | Draft | Note |
|---|---|---|---|---|---|---|---|
| def47dd614 | `public/app/features/dashboard-scene/scene/DashboardModePicker.tsx` | conflict, conflict | keeps the picker enabled on a new dashboard, and rewrites its conditions | adds Composer to the same button and conditions | leave it | - | what landed is neither side's version |
| f985c864c4 | `pkg/registry/backgroundsvcs/adapter/dependencies_test.go` | conflict, conflict | turns one test into a loop over two modules | adds a copy of the old test for a third module | leave it | - | what landed is ours' loop with the third module in its list |
| 914b50a2f1 | `public/app/core/components/AppChrome/AppChrome.tsx` | conflict, conflict | adds `<FeatureControlFloating />` after three elements | puts a new fullscreen condition on all three | leave it | - | only a person can say whether the new element needs that condition too |

<a id="files-r7"></a>
### R7: Both sides added the same thing in two ways

3 files. Verdict: leave it.

| Merge | File | Both side orders | Ours | Theirs | Verdict | Draft | Note |
|---|---|---|---|---|---|---|---|
| 9fd8f4c91a | `public/app/core/components/NestedFolderPicker/FolderRepo.tsx` | conflict, conflict | uses `<ReadOnlyBadge repoType={repoType} />` | uses `<ReadOnlyBadge isLocal={repoType === 'local'} />` | leave it | - | two interfaces for one new component. Ours landed |
| 9fd8f4c91a | `public/app/features/provisioning/components/ReadOnlyBadge.tsx` | conflict, conflict | adds the component with a `repoType` prop | adds it with an `isLocal` prop | leave it | - | as in `FolderRepo.tsx` |
| 514156d166 | `pkg/services/featuremgmt/toggles_gen.json` | conflict, conflict | adds the flag `flameGraph.tableNg` | adds the same flag with another time stamp, and a deleted older name | leave it | - | keep one of the two, then `make gen-feature-toggles`. The entry that landed is ours' |

<a id="files-r8"></a>
### R8: Both additions stay, but their order is a choice

2 files. Verdict: leave it.

| Merge | File | Both side orders | Ours | Theirs | Verdict | Draft | Note |
|---|---|---|---|---|---|---|---|
| 22c35e3440 | `public/app/features/dashboard-scene/pages/DashboardScenePage.tsx` | conflict, conflict | adds a banner to a page | adds another banner at the same place | leave it | - | both stay, but which one is on top is a choice. Theirs on top is what landed |
| f985c864c4 | `pkg/registry/backgroundsvcs/background_services.go` | conflict, conflict | adds a parameter to a function, and passes it on | adds another parameter at the same place | leave it | - | both stay, but callers in other files pass these by position |

<a id="files-r4"></a>
### R4: Both sides reworded the same text

1 file. Verdict: leave it.

| Merge | File | Both side orders | Ours | Theirs | Verdict | Draft | Note |
|---|---|---|---|---|---|---|---|
| f985c864c4 | `pkg/registry/backgroundsvcs/adapter/dependencies.go` | conflict, conflict | adds a module, and rewords a comment | adds another module, and rewords the same sentence | leave it | - | the constants alone could merge. The sentence that landed is a third version |

<a id="files-r6"></a>
### R6: One side deleted code that the other side uses

1 file. Verdict: leave it.

| Merge | File | Both side orders | Ours | Theirs | Verdict | Draft | Note |
|---|---|---|---|---|---|---|---|
| 9fd8f4c91a | `public/app/features/provisioning/hooks/useGetResourceRepositoryView.ts` | conflict, conflict | adds a check that uses `AnnoKeyManagerKind` and `ManagerKind` | removes their import and uses helpers instead | leave it | - | git merges it clean and wrong. Yonk is right to refuse. What landed rewrites ours' check with theirs' helper |
