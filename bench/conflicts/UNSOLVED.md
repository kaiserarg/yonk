# The 188 conflicts that no tool removes

In the benchmark run `bench/runs/20261224T133608Z-agent-prs-all`, 188 of the 347 files that git leaves in conflict stay in conflict with Yonk, Mergiraf and weave alike. This page lists every one, says whether there is one result both authors would accept, and drafts a bead for each kind that has one. The files the rivals do merge are in [README.md](README.md).

**103 of the 188 have one right answer, and 85 are real disagreements that must stay conflicts.** 97 of the 103 are in 11 kinds with at least 3 files, and each kind has a bead draft below. The other 6 are single cases.

Not all 97 can become clean merges in the merge driver:

- **38 need branch history (H1).** The driver sees only three files. This is the largest group, and it holds 9 of temporal's 29 files and all 11 real next.js merges' files.
- **10 need their generator to run (G1), and 3 need the repository's own merge driver (D1).** Yonk can say so, not solve them.
- **46 can be merged from the text**, 7 of them only by `yonk resolve`, because git calls no driver for a deleted file.

Yonk at e83e8590 still leaves all 188 in conflict, in both merge orders.

## Totals

| Kind | What it is | Files | Different conflicts | Verdict | Bead |
|---|---|--:|--:|---|---|
| H1 | One branch already holds the other side's exact file and moved on | 38 | 33 | one answer | [draft](#bead-h1) |
| T1 | Markdown table rows with different keys (changelog versions, inputs) | 12 | 12 | one answer | [draft](#bead-t1) |
| G1 | Generated file: only its generator knows the answer | 10 | 8 | one answer | [draft](#bead-g1) |
| F1 | One side deletes the text, the other only reformatted it | 8 | 8 | one answer | [draft](#bead-f1) |
| L1 | Plain-text lists: both only remove, or each adds its own block | 6 | 4 | one answer | [draft](#bead-l1) |
| E1 | Code edits that touch but change different lines | 6 | 6 | one answer | [draft](#bead-e1) |
| W1 | Different words inside one string (test lists, class names) | 4 | 4 | one answer | [draft](#bead-w1) |
| A1 | Each side adds a different named thing at the same place | 4 | 4 | one answer | [draft](#bead-a1) |
| Y1 | YAML: different keys, list items or steps side by side | 3 | 3 | one answer | [draft](#bead-y1) |
| S1 | Both sides made the same edit, and one or both did a little more | 3 | 3 | one answer | [draft](#bead-s1) |
| D1 | The repository names its own merge driver, which is not installed | 3 | 3 | one answer | [draft](#bead-d1) |
| O1 | One answer, but fewer than 3 files of its kind | 6 | 5 | one answer, no bead | - |
| R1 | Two different version numbers for one thing | 24 | 24 | leave it | - |
| R2 | The same release number used for two different changes | 10 | 10 | leave it | - |
| R3 | The incoming changelog row is for a lower version than one already there | 2 | 2 | leave it | - |
| R4 | Both sides reworded the same text | 11 | 11 | leave it | - |
| R5 | Both sides rewrote the same code or step | 20 | 16 | leave it | - |
| R6 | One side deleted or moved code that the other side changed | 11 | 11 | leave it | - |
| R7 | Both sides added the same thing in two ways, and nothing says which wins | 7 | 6 | leave it | - |
| all | | 188 | 173 | | |

"Different conflicts" counts a conflict once when two pairs share a PR and leave the same text in conflict.

## How each file was judged

All 105 merges were rebuilt from the public repositories, and the conflict in every file was read as base, ours and theirs. "Ours" and "theirs" are the first and second parent. A file gets the verdict of its hardest conflict.

- **One answer** means that both edits can be kept in full, or that something outside the file proves which side is later. It is a reading, not a test run: no merged result was compiled.
- **Real** means that a person has to choose. Two version numbers for one thing are always real here, even where taking the higher one is common.
- For H1, the history of both branches was searched for the other side's exact file. The 11 next.js files are recorded merges, so the person's result is known. The other 177 files are pairs of PRs that nobody merged with each other.

## Bead drafts

The sandbox that wrote this page has no Beads database, so these are drafts for the orchestrator to file. Each one: parent `yonk-cw5k9`, `metadata.track` = `conflicts`, `metadata.touches` as listed, and a dependency `discovered-from:yonk-cw5k9.13`. Acceptance for each: every listed file is replayed in both merge orders, each clean result is read by hand, each "must stay a conflict" case has a test, and no file under "leave it" becomes clean. Paths that do not exist yet are new files.

**Git must call Yonk first.** `yonk setup` writes no `.gitattributes` line for plain `.txt` files, `.mdx`, `.yaml` and `.yml` outside workflows and Compose files, `.prisma`, or `.env.example`. A rule for one of these (in F1, L1, A1, Y1, S1) does nothing in a real merge until its pattern is added, so test it with `git merge`, not only with `yonk merge`.

<a id="bead-h1"></a>
### H1: [P1] `yonk resolve`: when one branch already holds the other side's exact file and moved on, keep the later side

- **Files:** the 38 under [H1](#files-h1) below.
- **Rule:** Take the version of the branch whose own commits (since the merge base) once held the other side's exact file, byte for byte. That branch started from the other side's work and changed it on purpose. This is the per-file form of the walk in `absorbed.rs` (yonk-8d1p, yonk-b9fo). For 27 of the files, in 7 merges, the whole-tree walk already finds a parent commit, so `yonk restack` covers them; the other 11 need this rule.
- **Must stay a conflict:** The merge driver must not do this: it sees three files and no history, and "keep the longer side" was rejected in `docs/bench/STACKED_PR_RESTACK.md`. Accept a match only if (a) every file git leaves in conflict in that merge matches in the same direction, or (b) the file does not exist in the base. Without that guard, three version files match by chance and must stay conflicts: `version.properties` (36cd409719), amazon-ads `metadata.yaml` (8174f860ff) and ashby `metadata.yaml` (19ffbf8498). The sentry service-map test (7bfe1ab74a) also fails the guard and stays a conflict.
- **Notes:** Evidence: 11 of the files are in real next.js merges, and in all 11 the person kept exactly this side.
- **Touches:** `crates/yonk/src/absorbed.rs`, `crates/yonk/src/resolve.rs`, `crates/yonk/tests/later_side.rs`

<a id="bead-t1"></a>
### T1: [P1] Merge Markdown tables row by row, and keep changelog rows of different versions

- **Files:** the 12 under [T1](#files-t1) below.
- **Rule:** Inside a section, match table rows by their first cell and list items by their text. Compare cells without padding, so a re-aligned header is not an edit. A row added, removed or changed on one side takes that side. Rows both sides add at the same place are all kept: in a table whose first column is a version, highest first; otherwise ours first.
- **Must stay a conflict:** The same first cell added with different text (R2). In a version table, any new row of theirs that is lower than a new row of ours (R3). A cell both sides changed. A table with a repeated first cell. Merging main into the branch swaps the sides, so some right merges stay conflicts there; that is the safe direction.
- **Notes:** Evidence, from the changelogs on airbyte's main today: of the 11 changelog files here, 9 have both rows with their numbers unchanged; in one the incoming row became 7.0.0, and in one it is not there. In both R3 files and in all 8 R2 changelog tables a row was renumbered. `metadata.yaml` still conflicts in most of these merges, so a person still sees the version.
- **Touches:** `crates/yonk-core/src/structured/markdown.rs`, `crates/yonk-core/tests/markdown_table_rows.rs`

<a id="bead-g1"></a>
### G1: [P2] Say "regenerate this file" for a conflict in generated code, with the command when the repository names one

- **Files:** the 10 under [G1](#files-g1) below.
- **Rule:** Recognise generated files by their header (`// Code generated by protoc-gen-go. DO NOT EDIT.`) or by a path the repository lists in its Yonk config. Print the regenerate step, as `yonk lock fix` does for lockfiles.
- **Must stay a conflict:** All of them, until the generator has run. Never merge the text: the descriptor bytes in a `.pb.go` hold lengths and indexes, so a merge that looks right can be broken. Say "regenerate" only when the sources themselves merged cleanly.
- **Notes:** This does not lower the conflict count by itself; count these files separately.
- **Touches:** `crates/yonk-core/src/structured/generated.rs`, `crates/yonk/src/why_cmd.rs`, `crates/yonk/src/merge_cmd.rs`

<a id="bead-f1"></a>
### F1: [P2] Keep the deletion when the other side only reformatted the text

- **Files:** the 8 under [F1](#files-f1) below.
- **Rule:** When one side deletes a Markdown file or a stretch of it, and the other side's version is the base with only blank lines and table padding (spaces and the dashes of a `| --- |` row) changed, keep the deletion.
- **Must stay a conflict:** Any changed letter, digit or other punctuation. Any change inside a code fence, or to the indentation of a list or code line. Formats where blanks carry meaning (Python, YAML).
- **Notes:** Git never calls a merge driver when one side deleted the whole file, so 7 of the 8 need `yonk resolve`; `faq.mdx` needs the same check inside a file, where both sides also padded one table the same way.
- **Touches:** `crates/yonk-core/src/structured/format_only.rs`, `crates/yonk/src/resolve.rs`, `crates/yonk/tests/format_only_delete.rs`

<a id="bead-l1"></a>
### L1: [P2] Merge plain-text lists with comment headings, and removals in requirements files

- **Files:** the 6 under [L1](#files-l1) below.
- **Rule:** Cut a `.txt` list into blocks: comment lines and the entries under them, separated by blank lines. A block that one side adds or removes takes that side; blocks both sides add at the same place are all kept, ours first. In a requirements file, a line one side removed stays removed when the other side only added a different package.
- **Must stay a conflict:** A block one side removed and the other edited. An entry both sides add under different headings. The same heading with different entries. The same package on both sides with different limits. Prose, licenses and `CMakeLists.txt`.
- **Notes:** `failingTests.txt` belongs to yonk-cw5k9.12 (sorted lists without headings), whose open branch cb31dfd4 merges it to exactly the right lines when `yonk merge` is called directly. In a real `git merge` it still conflicts, because `yonk setup` writes no `*.txt` line; add that to yonk-cw5k9.12 or here. The other 5 files are for this bead. It changes the same `line_set.rs`, so build it after yonk-cw5k9.12.
- **Touches:** `crates/yonk-core/src/structured/line_set.rs`, `crates/yonk-core/src/structured/mod.rs`, `crates/yonk-core/tests/headed_text_lists.rs`

<a id="bead-e1"></a>
### E1: [P2] Merge code edits that touch but change different lines: imports, removed list items, JSX siblings

- **Files:** the 6 under [E1](#files-e1) below.
- **Rule:** Three narrow rules, not one general one. (1) Imports: merge the statements, and the names inside `{ }`, as a set. (2) Lists: both sides remove different fields, parameters, arguments or whole declarations, or one side adds an item where the other only changes the bracket around the list. (3) JSX: one side changes the tags around an element and the other the element, or one removes a sibling next to one the other adds.
- **Must stay a conflict:** Any line both sides changed. A name one side removes and the other side uses in a new place. Two statements in a function body whose order matters. General "neighbouring lines are fine" merging stays off.
- **Notes:** yonk-cw5k9.2 registered these three modules as empty; if a bead already fills one, add these files to it. `components.tsx` was renamed from `secondary.tsx` on one side, so it needs the rename followed first.
- **Touches:** `crates/yonk-core/src/merge/import_edits.rs`, `crates/yonk-core/src/merge/list_removals.rs`, `crates/yonk-core/src/merge/beside_statement.rs`

<a id="bead-w1"></a>
### W1: [P2] Merge word lists inside one string: `package.json` scripts and `className`

- **Files:** the 4 under [W1](#files-w1) below.
- **Rule:** Split a `package.json` script, or a `className` string, at spaces and merge the words three ways when the two sides change different words. In a script made of commands joined by `&&`, commands both sides append at the same place are all kept, ours first.
- **Must stay a conflict:** The same word changed on both sides. Words that touch in a script, unless both are whole `&&` commands or file paths. An option (`--x`) and its value. Two classes of the same family (`mt-1` and `mt-2` both new). Any other string.
- **Notes:** In the mlflow file both sides also add a script with a new name at the same place; keep both.
- **Touches:** `crates/yonk-core/src/structured/json.rs`, `crates/yonk-core/src/merge/string_words.rs`

<a id="bead-a1"></a>
### A1: [P2] Keep both when each side adds a different named thing at the same place

- **Files:** the 4 under [A1](#files-a1) below.
- **Rule:** Keep both, ours first, for: fields of a Prisma model (compare lines without their column padding), keys of an object literal, calls of one function whose first argument is a different string, and a bare declaration next to a statement that does not use its name.
- **Must stay a conflict:** The same name on both sides with different content. Two props on one JSX element (R7 has the example: one hides the explanation, the other sets it). Statements that share a name or return early.
- **Notes:** `generatedFieldRegistry.ts` is generated, but every entry is a separate key, so keeping both is right.
- **Touches:** `crates/yonk-core/src/structured/prisma.rs`, `crates/yonk-core/src/structured/mod.rs`, `crates/yonk-core/src/merge/object_keys.rs`, `crates/yonk-core/src/merge/beside_statement.rs`

<a id="bead-y1"></a>
### Y1: [P2] YAML: merge keys, list items and workflow steps that sit side by side

- **Files:** the 3 under [Y1](#files-y1) below.
- **Rule:** Merge a mapping key by key when one side adds a key next to one the other side changed or removed. Merge a list of items that have a `name:` by that name, for workflow steps and for other lists. Allow this for any YAML file whose three versions parse and print back unchanged.
- **Must stay a conflict:** The same key or the same scalar changed on both sides (every `dockerImageTag` in R1). A step one side changed and the other removed. Anchors, aliases, repeated names, several documents in one file.
- **Notes:** The third mlflow `triage.yml` (fcfbfd2b7c) must stay a conflict: both sides reworded the same messages.
- **Touches:** `crates/yonk-core/src/structured/yaml.rs`, `crates/yonk-core/src/structured/mod.rs`, `crates/yonk-core/src/structured/gha_pins.rs`, `crates/yonk-core/tests/yaml_side_by_side.rs`

<a id="bead-s1"></a>
### S1: [P3] Count an edit both sides made once, and merge the rest by token

- **Files:** the 3 under [S1](#files-s1) below.
- **Rule:** Compare a conflict token by token, with quote style ignored in TypeScript and JavaScript. Apply an edit both sides made once. If what is left on each side touches different tokens, keep it. Names in one `module.exports = { }` list are a set.
- **Must stay a conflict:** What is left overlaps. Both sides added new code with no base and one has more of it: the shorter side may have removed it (`actionSource.ts` and `onboarding.ts` in R7, and yonk-8d1p). Python and Go strings.
- **Notes:** yonk-cw5k9.2 registered `same_edit.rs` as empty.
- **Touches:** `crates/yonk-core/src/merge/same_edit.rs`, `crates/yonk-core/src/structured/dotenv.rs`, `crates/yonk-core/src/structured/mod.rs`

<a id="bead-d1"></a>
### D1: [P2] `yonk doctor` and `yonk why`: say when `.gitattributes` names a merge driver this clone has not installed

- **Files:** the 3 under [D1](#files-d1) below.
- **Rule:** For each `merge=<name>` in `.gitattributes` that is not built in and has no `merge.<name>.driver` in the git config, warn, and name the files it covers. Yonk keeps respecting the attribute.
- **Must stay a conflict:** The file itself, until the driver is installed. Yonk must not renumber codes on its own: only the repository knows that nothing refers to a number.
- **Notes:** Evidence: next.js ships this driver (`scripts/merge-errors-json`). Run by hand on these 3 files it merges all 3 and keeps every message of both sides.
- **Touches:** `crates/yonk/src/doctor.rs`, `crates/yonk/src/why_cmd.rs`

## Every file

<a id="files-h1"></a>
### H1: One branch already holds the other side's exact file and moved on

38 files. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| anthropics/claude-code-action+pairs | 414662af4d | `src/entrypoints/prepare.ts` | H1 | one answer |  |
| anthropics/claude-code-action+pairs | 49b890aa19 | `src/entrypoints/prepare.ts` | H1 | one answer |  |
| apache/airflow+pairs | 07a30a2450 | `.github/workflows/airflow-e2e-tests.yml` | H1 | one answer |  |
| calcom/cal.com+pairs | 3ac4342a75 | `packages/emails/templates/proration-invoice-email.ts` | H1 | one answer |  |
| calcom/cal.com+pairs | e08aa861ba | `packages/emails/templates/proration-invoice-email.ts` | H1 | one answer |  |
| calcom/cal.com+pairs | 3ac4342a75 | `packages/emails/templates/proration-reminder-email.ts` | H1 | one answer |  |
| calcom/cal.com+pairs | e08aa861ba | `packages/emails/templates/proration-reminder-email.ts` | H1 | one answer |  |
| getsentry/sentry+pairs | e8a4ee5da1 | `static/app/views/dashboards/widgets/heatMapWidget/utils/getHeatmapXAxisBucketInterval.spec.tsx` | H1 | one answer |  |
| getsentry/sentry+pairs | e8a4ee5da1 | `static/app/views/dashboards/widgets/heatMapWidget/utils/getHeatmapXAxisBucketInterval.tsx` | H1 | one answer |  |
| getsentry/sentry+pairs | e8a4ee5da1 | `static/app/views/dashboards/widgets/heatMapWidget/utils/getHeatmapYAxisBucketCount.spec.tsx` | H1 | one answer |  |
| getsentry/sentry+pairs | e8a4ee5da1 | `static/app/views/dashboards/widgets/heatMapWidget/utils/getHeatmapYAxisBucketCount.tsx` | H1 | one answer |  |
| microsoft/vscode-pull-request-github+pairs | 7a875ccce8 | `src/@types/vscode.proposed.chatParticipantPrivate.d.ts` | H1 | one answer |  |
| microsoft/vscode-pull-request-github+pairs | 8c74baf98c | `src/@types/vscode.proposed.chatParticipantPrivate.d.ts` | H1 | one answer |  |
| microsoft/vscode-pull-request-github+pairs | 7a875ccce8 | `src/@types/vscode.proposed.chatSessionsProvider.d.ts` | H1 | one answer |  |
| microsoft/vscode-pull-request-github+pairs | 8c74baf98c | `src/@types/vscode.proposed.chatSessionsProvider.d.ts` | H1 | one answer |  |
| mlflow/mlflow+pairs | 9e9ad6bce5 | `.claude/commands/resolve.md` | H1 | one answer |  |
| mlflow/mlflow+pairs | 9e9ad6bce5 | `.claude/skills/fetch-unresolved-comments/SKILL.md` | H1 | one answer |  |
| mlflow/mlflow+pairs | 9e9ad6bce5 | `.github/workflows/resolve.yml` | H1 | one answer |  |
| temporalio/temporal+pairs | 8b7fe00d20 | `chasm/lib/namespacereplication/component.go` | H1 | one answer |  |
| temporalio/temporal+pairs | 8b7fe00d20 | `chasm/lib/namespacereplication/component_test.go` | H1 | one answer |  |
| temporalio/temporal+pairs | 8b7fe00d20 | `chasm/lib/namespacereplication/gen/namespacereplicationpb/v1/message.pb.go` | H1 | one answer |  |
| temporalio/temporal+pairs | 8b7fe00d20 | `chasm/lib/namespacereplication/library.go` | H1 | one answer |  |
| temporalio/temporal+pairs | 8b7fe00d20 | `chasm/lib/namespacereplication/peer_applier.go` | H1 | one answer |  |
| temporalio/temporal+pairs | 8b7fe00d20 | `chasm/lib/namespacereplication/proto/v1/message.proto` | H1 | one answer |  |
| temporalio/temporal+pairs | 8b7fe00d20 | `chasm/lib/namespacereplication/statemachine.go` | H1 | one answer |  |
| temporalio/temporal+pairs | 8b7fe00d20 | `chasm/lib/namespacereplication/tasks.go` | H1 | one answer |  |
| temporalio/temporal+pairs | 8b7fe00d20 | `chasm/lib/namespacereplication/tasks_test.go` | H1 | one answer |  |
| vercel/next.js | 2d316fa3f3 | `packages/next/src/server/switchyard/direct.go` | H1 | one answer |  |
| vercel/next.js | 2d316fa3f3 | `packages/next/src/server/switchyard/direct_test.go` | H1 | one answer |  |
| vercel/next.js | 5f3076cc2b | `packages/next/src/server/switchyard/direct_test.go` | H1 | one answer |  |
| vercel/next.js | 8e95d01ca0 | `packages/next/src/server/switchyard/direct_test.go` | H1 | one answer |  |
| vercel/next.js | 5f3076cc2b | `packages/next/src/server/switchyard/routing/decide.go` | H1 | one answer |  |
| vercel/next.js | 8e95d01ca0 | `packages/next/src/server/switchyard/routing/decide.go` | H1 | one answer |  |
| vercel/next.js | 8e95d01ca0 | `packages/next/src/server/switchyard/routing/testdata/decide.json` | H1 | one answer |  |
| vercel/next.js | 2d316fa3f3 | `test/production/app-dir/switchyard-go/switchyard-go-direct.test.ts` | H1 | one answer |  |
| vercel/next.js | 5f3076cc2b | `test/production/app-dir/switchyard-go/switchyard-go-direct.test.ts` | H1 | one answer |  |
| vercel/next.js | 8e95d01ca0 | `test/production/app-dir/switchyard-go/switchyard-go-direct.test.ts` | H1 | one answer |  |
| vercel/next.js | 2d316fa3f3 | `test/production/app-dir/switchyard-go/switchyard-go.test.ts` | H1 | one answer |  |

<a id="files-t1"></a>
### T1: Markdown table rows with different keys (changelog versions, inputs)

12 files. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| airbytehq/airbyte+pairs | 103e2051a5 | `docs/integrations/sources/amazon-seller-partner.md` | T1 | one answer |  |
| airbytehq/airbyte+pairs | ec072dfd4d | `docs/integrations/sources/amazon-seller-partner.md` | T1 | one answer |  |
| airbytehq/airbyte+pairs | 531e62908f | `docs/integrations/sources/calendly.md` | T1 | one answer | also list items and table rows |
| airbytehq/airbyte+pairs | eb9daf2a7c | `docs/integrations/sources/granola.md` | T1 | one answer |  |
| airbytehq/airbyte+pairs | 22203ee8a8 | `docs/integrations/sources/hubspot.md` | T1 | one answer |  |
| airbytehq/airbyte+pairs | 0735541267 | `docs/integrations/sources/jira.md` | T1 | one answer |  |
| airbytehq/airbyte+pairs | 422f755552 | `docs/integrations/sources/linear.md` | T1 | one answer | also a section added next to a removed one |
| airbytehq/airbyte+pairs | d925ddad8f | `docs/integrations/sources/shopify.md` | T1 | one answer | one side also re-aligned the header |
| airbytehq/airbyte+pairs | dc5aa82334 | `docs/integrations/sources/shopify.md` | T1 | one answer |  |
| airbytehq/airbyte+pairs | 1584ed783b | `docs/integrations/sources/youtube-analytics.md` | T1 | one answer |  |
| airbytehq/airbyte+pairs | 2d3b0dee3e | `docs/integrations/sources/zendesk-support.md` | T1 | one answer |  |
| anthropics/claude-code-action+pairs | 7e06a560e2 | `README.md` | T1 | one answer | an inputs table, not a changelog |

<a id="files-g1"></a>
### G1: Generated file: only its generator knows the answer

10 files. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| microsoft/typescript-go+pairs | 4d94e863f1 | `testdata/baselines/reference/submodule/compiler/declarationEmitTypeofThisInClass.js` | G1 | one answer |  |
| microsoft/typescript-go+pairs | 4d94e863f1 | `testdata/baselines/reference/submodule/compiler/declarationEmitTypeofThisInClass.js.diff` | G1 | one answer |  |
| microsoft/typescript-go+pairs | 4d94e863f1 | `testdata/baselines/reference/submodule/compiler/initializerWithThisPropertyAccess.js.diff` | G1 | one answer |  |
| microsoft/typescript-go+pairs | 4d94e863f1 | `testdata/baselines/reference/submodule/conformance/definiteAssignmentAssertions.js` | G1 | one answer |  |
| microsoft/typescript-go+pairs | 4d94e863f1 | `testdata/baselines/reference/submodule/conformance/definiteAssignmentAssertions.js.diff` | G1 | one answer |  |
| microsoft/typescript-go+pairs | 4d94e863f1 | `testdata/baselines/reference/submodule/conformance/importEqualsDeclaration.js.diff` | G1 | one answer |  |
| temporalio/temporal+pairs | 608d19275e | `api/matchingservice/v1/request_response.pb.go` | G1 | one answer |  |
| temporalio/temporal+pairs | ad5ad94110 | `api/matchingservice/v1/request_response.pb.go` | G1 | one answer |  |
| temporalio/temporal+pairs | 608d19275e | `api/matchingservice/v1/service.pb.go` | G1 | one answer |  |
| temporalio/temporal+pairs | ad5ad94110 | `api/matchingservice/v1/service.pb.go` | G1 | one answer |  |

<a id="files-f1"></a>
### F1: One side deletes the text, the other only reformatted it

8 files. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| mlflow/mlflow+pairs | 20e6e109ed | `docs/docs/genai/developer-workflow/index.mdx` | F1 | one answer |  |
| mlflow/mlflow+pairs | 20e6e109ed | `docs/docs/genai/developer-workflow/phase1-build-improve.mdx` | F1 | one answer |  |
| mlflow/mlflow+pairs | 20e6e109ed | `docs/docs/genai/developer-workflow/phase2-systematically-test.mdx` | F1 | one answer |  |
| mlflow/mlflow+pairs | 20e6e109ed | `docs/docs/genai/developer-workflow/phase3-monitor.mdx` | F1 | one answer |  |
| mlflow/mlflow+pairs | 20e6e109ed | `docs/docs/genai/overview/index.mdx` | F1 | one answer |  |
| mlflow/mlflow+pairs | 20e6e109ed | `docs/docs/genai/overview/key-challenges.mdx` | F1 | one answer |  |
| mlflow/mlflow+pairs | 20e6e109ed | `docs/docs/genai/overview/why-mlflow.mdx` | F1 | one answer |  |
| mlflow/mlflow+pairs | 20e6e109ed | `docs/docs/genai/tracing/faq.mdx` | F1 | one answer |  |

<a id="files-l1"></a>
### L1: Plain-text lists: both only remove, or each adds its own block

6 files. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| microsoft/typescript-go+pairs | 12b83bb6ca | `internal/fourslash/_scripts/failingTests.txt` | L1 | one answer | for yonk-cw5k9.12 |
| microsoft/typescript-go+pairs | 7e6afcf04f | `testdata/submoduleAccepted.txt` | L1 | one answer |  |
| microsoft/typescript-go+pairs | a1575b4f15 | `testdata/submoduleAccepted.txt` | L1 | one answer |  |
| microsoft/typescript-go+pairs | 386d43b962 | `testdata/submoduleTriaged.txt` | L1 | one answer |  |
| microsoft/typescript-go+pairs | da38c7bef5 | `testdata/submoduleTriaged.txt` | L1 | one answer |  |
| mlflow/mlflow+pairs | e4bcb57367 | `requirements/core-requirements.txt` | L1 | one answer |  |

<a id="files-e1"></a>
### E1: Code edits that touch but change different lines

6 files. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| cline/cline+pairs | edd5a6498e | `apps/examples/desktop-app/webview/app/page.tsx` | E1 | one answer |  |
| continuedev/continue+pairs | 49754406b3 | `src/commands/chat.ts` | E1 | one answer |  |
| getsentry/sentry+pairs | 6dcb12a3d5 | `static/app/views/navigation/secondary/components.tsx` | E1 | one answer | renamed on one side |
| getsentry/sentry+pairs | 6dcb12a3d5 | `static/app/views/navigation/secondary/secondarySidebar.tsx` | E1 | one answer |  |
| getsentry/sentry+pairs | 348b1074db | `static/app/views/performance/transactionSummary/transactionEvents/eventsTable.tsx` | E1 | one answer |  |
| mlflow/mlflow+pairs | 445ab459e1 | `dev/generate_protos.py` | E1 | one answer |  |

<a id="files-w1"></a>
### W1: Different words inside one string (test lists, class names)

4 files. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| calcom/cal.com+pairs | 9cad9ea170 | `packages/ui/components/dialog/ConfirmationDialogContent.tsx` | W1 | one answer |  |
| cline/cline+pairs | cee60702d8 | `apps/examples/desktop-app/package.json` | W1 | one answer |  |
| cline/cline+pairs | edd5a6498e | `apps/examples/desktop-app/package.json` | W1 | one answer |  |
| mlflow/mlflow+pairs | 0c64fe41c7 | `libs/typescript/package.json` | W1 | one answer |  |

<a id="files-a1"></a>
### A1: Each side adds a different named thing at the same place

4 files. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| calcom/cal.com+pairs | bb8b0fe351 | `packages/prisma/schema.prisma` | A1 | one answer |  |
| getsentry/sentry+pairs | 84cc5beb9b | `src/sentry/features/temporary.py` | A1 | one answer |  |
| getsentry/sentry+pairs | 9fab05816b | `static/app/components/core/form/generatedFieldRegistry.ts` | A1 | one answer |  |
| microsoft/vscode-pull-request-github+pairs | a1faad67b2 | `src/lm/tools/copilotRemoteAgentTool.ts` | A1 | one answer |  |

<a id="files-y1"></a>
### Y1: YAML: different keys, list items or steps side by side

3 files. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| airbytehq/airbyte+pairs | c83455103b | `airbyte-integrations/connectors/source-facebook-marketing/acceptance-test-config.yml` | Y1 | one answer |  |
| mlflow/mlflow+pairs | 7e9c0297cc | `.github/workflows/triage.yml` | Y1 | one answer |  |
| mlflow/mlflow+pairs | 91e954cc4b | `.github/workflows/triage.yml` | Y1 | one answer |  |

<a id="files-s1"></a>
### S1: Both sides made the same edit, and one or both did a little more

3 files. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| calcom/cal.com+pairs | f85ca9abc0 | `.env.example` | S1 | one answer |  |
| mlflow/mlflow+pairs | 20e6e109ed | `docs/docusaurus.config.ts` | S1 | one answer |  |
| vercel/next.js+pairs | 8e3666b134 | `scripts/pr-status.js` | S1 | one answer |  |

<a id="files-d1"></a>
### D1: The repository names its own merge driver, which is not installed

3 files. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| vercel/next.js+pairs | 3a35b14b1f | `packages/next/errors.json` | D1 | one answer |  |
| vercel/next.js+pairs | ab02e3ea64 | `packages/next/errors.json` | D1 | one answer |  |
| vercel/next.js+pairs | e585ab4d57 | `packages/next/errors.json` | D1 | one answer |  |

<a id="files-o1"></a>
### O1: One answer, but fewer than 3 files of its kind

6 files. Verdict: one answer, no bead.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| airbytehq/airbyte+pairs | a78ae0cd5e | `docs/integrations/sources/recurly.md` | O1 | one answer, no bead | one side adds list items, the other rewrites every link in the list |
| anthropics/claude-code-action+pairs | e8531714a8 | `docs/security.md` | O1 | one answer, no bead | different sentences of one paragraph |
| microsoft/typescript-go+pairs | 12b83bb6ca | `internal/ls/change/tracker.go` | O1 | one answer, no bead | an argument added to a call the other side rewrote |
| mlflow/mlflow+pairs | 505fb91189 | `tests/server/job/test_endpoint.py` | O1 | one answer, no bead | edits inside a block the other side wrapped in `with` |
| mlflow/mlflow+pairs | 78ef7504b1 | `tests/server/job/test_endpoint.py` | O1 | one answer, no bead | the same conflict as in 505fb91189 |
| getsentry/sentry+pairs | 7bfe1ab74a | `tests/sentry/seer/explorer/test_explorer_service_map_utils.py` | O1 | one answer, no bead | ours was built on theirs, but the merge fails the H1 guard |

<a id="files-r1"></a>
### R1: Two different version numbers for one thing

24 files. Verdict: leave it.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| airbytehq/airbyte+pairs | 36cd409719 | `airbyte-cdk/bulk/core/extract/version.properties` | R1 | leave it |  |
| airbytehq/airbyte+pairs | 8174f860ff | `airbyte-integrations/connectors/source-amazon-ads/metadata.yaml` | R1 | leave it |  |
| airbytehq/airbyte+pairs | 103e2051a5 | `airbyte-integrations/connectors/source-amazon-seller-partner/metadata.yaml` | R1 | leave it |  |
| airbytehq/airbyte+pairs | 19ffbf8498 | `airbyte-integrations/connectors/source-ashby/metadata.yaml` | R1 | leave it |  |
| airbytehq/airbyte+pairs | 531e62908f | `airbyte-integrations/connectors/source-calendly/metadata.yaml` | R1 | leave it |  |
| airbytehq/airbyte+pairs | 07c35de858 | `airbyte-integrations/connectors/source-google-analytics-data-api/metadata.yaml` | R1 | leave it |  |
| airbytehq/airbyte+pairs | eb9daf2a7c | `airbyte-integrations/connectors/source-granola/metadata.yaml` | R1 | leave it |  |
| airbytehq/airbyte+pairs | 22203ee8a8 | `airbyte-integrations/connectors/source-hubspot/metadata.yaml` | R1 | leave it |  |
| airbytehq/airbyte+pairs | 0735541267 | `airbyte-integrations/connectors/source-jira/metadata.yaml` | R1 | leave it |  |
| airbytehq/airbyte+pairs | 82c3ac889a | `airbyte-integrations/connectors/source-jira/metadata.yaml` | R1 | leave it |  |
| airbytehq/airbyte+pairs | 422f755552 | `airbyte-integrations/connectors/source-linear/metadata.yaml` | R1 | leave it |  |
| airbytehq/airbyte+pairs | d925ddad8f | `airbyte-integrations/connectors/source-shopify/metadata.yaml` | R1 | leave it |  |
| airbytehq/airbyte+pairs | dc5aa82334 | `airbyte-integrations/connectors/source-shopify/metadata.yaml` | R1 | leave it |  |
| airbytehq/airbyte+pairs | d925ddad8f | `airbyte-integrations/connectors/source-shopify/pyproject.toml` | R1 | leave it |  |
| airbytehq/airbyte+pairs | dc5aa82334 | `airbyte-integrations/connectors/source-shopify/pyproject.toml` | R1 | leave it |  |
| airbytehq/airbyte+pairs | 1584ed783b | `airbyte-integrations/connectors/source-youtube-analytics/metadata.yaml` | R1 | leave it |  |
| airbytehq/airbyte+pairs | 2d3b0dee3e | `airbyte-integrations/connectors/source-zendesk-support/metadata.yaml` | R1 | leave it |  |
| calcom/cal.com+pairs | c2c1b56a54 | `apps/api/v2/package.json` | R1 | leave it |  |
| calcom/cal.com+pairs | c2c1b56a54 | `yarn.lock` | R1 | leave it | follows `package.json` |
| langchain-ai/langgraph+pairs | a025f25792 | `libs/langgraph/pyproject.toml` | R1 | leave it |  |
| langchain-ai/langgraph+pairs | a025f25792 | `libs/langgraph/uv.lock` | R1 | leave it | follows `pyproject.toml` |
| temporalio/temporal+pairs | 9123c692db | `go.mod` | R1 | leave it |  |
| temporalio/temporal+pairs | 95b4937fdf | `go.mod` | R1 | leave it |  |
| temporalio/temporal+pairs | c5ac903d42 | `go.mod` | R1 | leave it |  |

<a id="files-r2"></a>
### R2: The same release number used for two different changes

10 files. Verdict: leave it.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| airbytehq/airbyte+pairs | 36cd409719 | `airbyte-cdk/bulk/core/extract/changelog.md` | R2 | leave it |  |
| airbytehq/airbyte+pairs | e67f0734cc | `airbyte-cdk/bulk/core/load/changelog.md` | R2 | leave it |  |
| airbytehq/airbyte+pairs | cbaf885ac5 | `airbyte-cdk/java/airbyte-cdk/README.md` | R2 | leave it |  |
| airbytehq/airbyte+pairs | 8174f860ff | `docs/integrations/sources/amazon-ads.md` | R2 | leave it |  |
| airbytehq/airbyte+pairs | 19ffbf8498 | `docs/integrations/sources/ashby.md` | R2 | leave it |  |
| airbytehq/airbyte+pairs | d4b8d307c0 | `docs/integrations/sources/ashby.md` | R2 | leave it |  |
| airbytehq/airbyte+pairs | bf79d4a58c | `docs/integrations/sources/callrail.md` | R2 | leave it |  |
| airbytehq/airbyte+pairs | 997abaebe9 | `docs/integrations/sources/facebook-marketing.md` | R2 | leave it |  |
| airbytehq/airbyte+pairs | 7f6678ae36 | `docs/integrations/sources/google-analytics-data-api.md` | R2 | leave it |  |
| airbytehq/airbyte+pairs | ad6b969ac9 | `docs/integrations/sources/postgres.md` | R2 | leave it |  |

<a id="files-r3"></a>
### R3: The incoming changelog row is for a lower version than one already there

2 files. Verdict: leave it.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| airbytehq/airbyte+pairs | 07c35de858 | `docs/integrations/sources/google-analytics-data-api.md` | R3 | leave it |  |
| airbytehq/airbyte+pairs | 82c3ac889a | `docs/integrations/sources/jira.md` | R3 | leave it |  |

<a id="files-r4"></a>
### R4: Both sides reworded the same text

11 files. Verdict: leave it.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| airbytehq/airbyte+pairs | cd5f39805f | `docs/ai-agents/get-started/choose-how-to-use.md` | R4 | leave it |  |
| airbytehq/airbyte+pairs | cd5f39805f | `docs/ai-agents/get-started/developer-quickstart/readme.md` | R4 | leave it |  |
| airbytehq/airbyte+pairs | cd5f39805f | `docs/ai-agents/get-started/developer-quickstart/skills/lovable.md` | R4 | leave it |  |
| airbytehq/airbyte+pairs | cd5f39805f | `docs/ai-agents/get-started/developer-quickstart/tutorial-fastmcp.md` | R4 | leave it |  |
| airbytehq/airbyte+pairs | cd5f39805f | `docs/ai-agents/get-started/developer-quickstart/tutorial-langchain.md` | R4 | leave it |  |
| airbytehq/airbyte+pairs | cd5f39805f | `docs/ai-agents/get-started/developer-quickstart/tutorial-pydantic.md` | R4 | leave it |  |
| airbytehq/airbyte+pairs | cd5f39805f | `docs/ai-agents/get-started/what-is-airbyte-agents.md` | R4 | leave it |  |
| airbytehq/airbyte+pairs | cd5f39805f | `docs/ai-agents/interfaces/sdk/readme.md` | R4 | leave it |  |
| airbytehq/airbyte+pairs | 9eed7bb096 | `docs/integrations/sources/incident-io.md` | R4 | leave it |  |
| airbytehq/airbyte+pairs | dfa59d6aaf | `docs/integrations/sources/slack.md` | R4 | leave it |  |
| airbytehq/airbyte+pairs | e73ddd310b | `docs/integrations/sources/slack.md` | R4 | leave it |  |

<a id="files-r5"></a>
### R5: Both sides rewrote the same code or step

20 files. Verdict: leave it.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| airbytehq/airbyte+pairs | 36cd409719 | `airbyte-cdk/bulk/toolkits/extract-cdc/build.gradle` | R5 | leave it |  |
| calcom/cal.com+pairs | c9718fab68 | `apps/web/app/api/cron/selected-calendars/__tests__/cron.test.ts` | R5 | leave it |  |
| calcom/cal.com+pairs | c9718fab68 | `packages/app-store/_utils/getCalendar.ts` | R5 | leave it |  |
| getsentry/sentry+pairs | 7bfe1ab74a | `src/sentry/seer/explorer/explorer_service_map_utils.py` | R5 | leave it | same merge as the service-map test in O1 |
| getsentry/sentry+pairs | efe9d6eafc | `static/app/components/core/slot/slot.tsx` | R5 | leave it |  |
| microsoft/typescript-go+pairs | b093b92622 | `internal/ls/string_completions.go` | R5 | leave it |  |
| mlflow/mlflow+pairs | fcfbfd2b7c | `.github/workflows/triage.yml` | R5 | leave it | both reword the same messages |
| mlflow/mlflow+pairs | 6a40abe5cd | `mlflow/genai/evaluation/harness.py` | R5 | leave it |  |
| temporalio/temporal+pairs | 44d06c6d64 | `chasm/lib/callback/invocable_internal.go` | R5 | leave it | theirs adds an early return that ours' outcome would miss |
| temporalio/temporal+pairs | 7d9a9c9420 | `chasm/lib/callback/invocable_internal.go` | R5 | leave it | theirs adds an early return that ours' outcome would miss |
| temporalio/temporal+pairs | 5aa72c6c02 | `chasm/lib/nexusoperation/fx.go` | R5 | leave it |  |
| temporalio/temporal+pairs | 8985019bee | `chasm/lib/nexusoperation/fx.go` | R5 | leave it |  |
| temporalio/temporal+pairs | 5aa72c6c02 | `chasm/lib/nexusoperation/library.go` | R5 | leave it |  |
| temporalio/temporal+pairs | 8985019bee | `chasm/lib/nexusoperation/library.go` | R5 | leave it |  |
| temporalio/temporal+pairs | 5aa72c6c02 | `chasm/lib/nexusoperation/operation_tasks.go` | R5 | leave it |  |
| temporalio/temporal+pairs | 8985019bee | `chasm/lib/nexusoperation/operation_tasks.go` | R5 | leave it |  |
| temporalio/temporal+pairs | a3c18a4280 | `common/wideevents/replication_events.go` | R5 | leave it |  |
| temporalio/temporal+pairs | 742b5fe3a1 | `service/matching/simple_partition_scaler.go` | R5 | leave it |  |
| temporalio/temporal+pairs | 7beab7ea49 | `service/worker/workerdeployment/client.go` | R5 | leave it |  |
| temporalio/temporal+pairs | a0612b2b61 | `service/worker/workerdeployment/client.go` | R5 | leave it |  |

<a id="files-r6"></a>
### R6: One side deleted or moved code that the other side changed

11 files. Verdict: leave it.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| calcom/cal.com+pairs | 5a057c038d | `packages/features/booking-audit/lib/service/booking-audit.integration-test.ts` | R6 | leave it |  |
| getsentry/sentry+pairs | 461c234fc8 | `src/sentry/dynamic_sampling/per_org/calculations.py` | R6 | leave it |  |
| getsentry/sentry+pairs | 461c234fc8 | `src/sentry/dynamic_sampling/per_org/scheduler.py` | R6 | leave it |  |
| getsentry/sentry+pairs | e6a0ea2b08 | `static/app/components/events/interfaces/keyValueList/index.tsx` | R6 | leave it |  |
| getsentry/sentry+pairs | 348b1074db | `static/app/components/events/opsBreakdown.tsx` | R6 | leave it |  |
| getsentry/sentry+pairs | 88145aa3c7 | `static/app/views/explore/spans/spansQueryParamsProvider.tsx` | R6 | leave it |  |
| getsentry/sentry+pairs | 461c234fc8 | `tests/sentry/dynamic_sampling/per_org/test_scheduler.py` | R6 | leave it |  |
| microsoft/typescript-go+pairs | 9b3ad85cb7 | `internal/lsp/server.go` | R6 | leave it | delete against edit |
| mlflow/mlflow+pairs | 20e6e109ed | `docs/sidebarsGenAI.ts` | R6 | leave it |  |
| mlflow/mlflow+pairs | 20e6e109ed | `mlflow/server/js/src/experiment-tracking/reducers/Reducers.test.ts` | R6 | leave it |  |
| temporalio/temporal+pairs | ef15159a41 | `tests/worker_deployment_version_test.go` | R6 | leave it |  |

<a id="files-r7"></a>
### R7: Both sides added the same thing in two ways, and nothing says which wins

7 files. Verdict: leave it.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| calcom/cal.com+pairs | 8752786e4b | `packages/features/booking-audit/lib/types/actionSource.ts` | R7 | leave it | one list has one more value, no history to say why |
| continuedev/continue+pairs | 13339aa4ee | `src/onboarding.ts` | R7 | leave it | one condition has one more line, no history to say why |
| getsentry/sentry+pairs | 93d7ac8b0d | `tests/js/sentry-test/reactTestingLibrary.tsx` | R7 | leave it | two wrappers, either order |
| mlflow/mlflow+pairs | 20e6e109ed | `dev/clint/tests/rules/conftest.py` | R7 | leave it | `Config.load()` against `Config()` |
| mlflow/mlflow+pairs | 20e6e109ed | `dev/clint/tests/rules/test_lazy_builtin_import.py` | R7 | leave it |  |
| vercel/next.js+pairs | 6f6441d10a | `packages/next/src/next-devtools/dev-overlay/container/errors.tsx` | R7 | leave it | one hides the explanation, the other sets it |
| vercel/next.js+pairs | 7fd599591f | `packages/next/src/next-devtools/dev-overlay/container/errors.tsx` | R7 | leave it | one hides the explanation, the other sets it |
