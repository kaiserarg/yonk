# Four conflicts that built rules decline

The tickets for these four files are closed, but the files still conflict. This page says why.

**Three must stay a conflict, because a safety check that has its own tests refuses them. One, `useDataExport.ts`, has one right answer and gets a [follow-up](#follow-up).**

Tested with public main 11bca26 (after yonk-k6kjg, PR #945). No wrong clean merge of these four files was found.

| File | ours into theirs, theirs into ours | One result keeps both edits? | What stops Yonk | Verdict |
|---|---|---|---|---|
| microsoft/typescript-go 45029031a4 `internal/compiler/program.go` | conflict, conflict | two, which differ only in order | The function that both new blocks call writes to the program | must stay a conflict |
| getsentry/sentry 980c0072c1 `static/app/views/dashboards/controls.tsx` | conflict, conflict | yes | No rule for this shape, and two safety checks would refuse the file | must stay a conflict |
| getsentry/sentry b964f51d73 `static/app/views/issueList/actions/utils.tsx` | conflict, conflict | yes | `list_removals.rs` refuses a parameter removed beside an added one | must stay a conflict |
| getsentry/sentry 0bf7e17b6a `static/app/components/exports/useDataExport.ts` | conflict, conflict | yes | An interface became a type alias, so the whole file is merged by lines | one right answer |

## How this was checked

- `replay.py` ran all four in both side orders. "Ours" and "theirs" are the first and second parent.
- The result that keeps both edits was written by hand for each file. Each one is byte for byte a result that `cases.json` already marks `right`.
- Each cause was tested by removing only that cause from the real versions and merging again, in both orders.
- For `useDataExport.ts`, `controls.tsx` and `utils.tsx`, a scratch build outside this repo also printed which check said no.
- No merged result was compiled or run, and no rule was built.

## The files

### `program.go` (45029031a4)

- **Ours** adds an `if` block about `ModuleResolution` and **theirs** one about `DownlevelIteration`, at the same place. Both call the local closure `createRemovedOptionDiagnostic`. Ours also makes two edits elsewhere.
- **Both fit, in either order.** The order only decides which message is appended first, and `GetProgramDiagnostics` sorts them.
- **Two causes, both in `both_added_statements.rs`:**
  1. The closure may only pass its own parameters on. This one calls other closures of the file, and they append to `p.programDiagnostics`.
  2. `options` comes from `p.Options()`, which calls a method of another file. The rule can't see that this only reads.
- **Test:** the file merges clean only when both are replaced, by a closure that passes its parameters on and by a plain value for `options`. Either one alone still conflicts.
- **`p.opts.CreateCheckerPool(p)` is not a cause.** Replacing it changes nothing, alone or with the others.
- **Why it stays:** `tests/both_added_statements.rs` keeps a function that writes, or calls a helper that writes, a conflict. Merging this file needs proof, across several closures and another file, that the write never reaches what the other condition reads. That means loosening both checks for one file.

### `controls.tsx` (980c0072c1)

- **Ours** adds a revisions button after `{renderEditButton(hasFeature)}`. **Theirs** puts that expression under `!hasPageFrameFeature` and, directly above it, moves two elements there and adds a new edit button.
- **Both fit:** the new button goes after the now conditional one.
- **Cause:** the two edits touch. With one unchanged line between them, or without either edit, the file merges clean. It still conflicts when theirs only adds the condition, so the moved lines are not the cause.
- **Where a rule would go:** `beside_statement.rs`, in `jsx`. No rule there covers a new condition beside a new element.
- **Why it stays:** such a rule could not merge this file without dropping two checks.
  - `tests/list_removals.rs` lists the look-alikes that a rule for this shape must keep as conflicts. One is the same tag on both sides, and here both sides' changed lines have a `<Feature>`.
  - Every rule in `jsx` asks `list_removals::independent`, which refuses new code that uses a name on a line the other side changed. On the real file it says no: both sides' changed lines use `Feature`, `features`, `dashboard` and `hasFeature`.

### `utils.tsx` (b964f51d73)

- **Ours** removes the parameter `onError` from `performBulkUpdate`: its name, its type and its one use. **Theirs** adds the parameter `sort` directly above it, in the names and in the types.
- **Both fit:** `sort` is added and `onError` is gone. The parameters are the keys of one object, so their order does not matter.
- **Cause:** the two edits touch, in both lists. With one unchanged line between them the file merges clean. `both_removed` in `list_removals.rs` merges only when both sides just remove items.
- **Why it stays:** `a_parameter_removed_next_to_an_added_one_conflicts` in `tests/list_removals.rs` is this exact shape. The callers decide: one that starts to pass the removed name breaks.
- **For a later review of that rule:** `list_removals::independent`, the whole-file check that guards two removals, finds nothing in common between the two sides here. A caller in another file is not seen, but that is also true for two removals, which merge today. One file is not a reason to change it.

### `useDataExport.ts` (0bf7e17b6a)

- **Ours** replaces `interface DataExportPayload` by several new interfaces and a type alias of the same name, and adds three imports. **Theirs** replaces the import of `createLogDownloadFilename` by `createExportFilename`, and its one use.
- **Both fit:** theirs does not touch the interface, and ours does not touch the call. The imports are different ones.
- **yonk-k6kjg (PR #945) does not settle it.** That rule is for two sides that made the same import edit and differ in blank lines. The import conflict itself is no longer the problem: with only the import edits of both sides, or with ours' imports and the old interface, the file merges clean.
- **Two causes.** Both make Yonk throw its merge away and use git's line merge, which conflicts on the imports.
  1. `kind_changed` in `parse/ecma.rs`. Yonk splits an interface into its members but keeps a type alias whole. When one name is split in one version and whole in another, the merge can't pair them, so it falls back. This happens in both orders, although theirs left the interface as it was.
  2. Only when ours' branch is the one merged in: Yonk takes `DataExportPayload` for renamed to the new `DataExportPayloadBase`. It then finds the old members `format` and `limit` in the wrong place and falls back.
- **Test:** giving the type alias another name removes the first cause, and ours into theirs merges clean. Without `DataExportPayloadBase` as well, both orders do.
- **Test in a scratch build:** with `kind_changed` switched off, ours into theirs gives exactly the right result. The other order still stops at the second cause.

<a id="follow-up"></a>
## Follow-up

This is a draft for the orchestrator to file: parent `yonk-cw5k9`, `metadata.track` = `conflicts`, `metadata.touches` as listed. The sandbox that wrote this page has no Beads database, so it could not look for an open bead that covers it.

### [P2] TypeScript: keep the entity merge when one side turns an interface into a type alias and the other left it alone

- **Files:** `useDataExport.ts` (0bf7e17b6a).
- **Rule:** `kind_changed` stops the merge only if both sides touched that name. When one side's whole declaration, members included, is the same text as in base, there is nothing to pair: the result must hold the other side's version, once. Also, don't take a removed interface for renamed when that side still declares its name.
- **Must stay a conflict:** Any edit by the other side to the interface, its members or a comment on it. A name that both sides changed to another kind. A name declared twice (a class and a namespace, or merged interfaces). An enum, where a member's value can depend on the one before it. A test suite that is split in one version and whole in another. Anything the checks of the result refuse today.
- **Touches:** `crates/yonk-core/src/merge.rs` (needed: it makes the call after the merge, and places the members), `crates/yonk-core/src/parse/ecma.rs`, `crates/yonk-core/src/matching.rs`, and a new `crates/yonk-core/tests/interface_to_type.rs`.
- **Acceptance:** the file merges to its `right` result in both orders, each "must stay a conflict" case has a test, and no other file of `cases.json` becomes `wrong`.
- **Notes:** This narrows when the check is asked, and does not remove it. With `kind_changed` switched off in a scratch build, a replay of all 103 files of `cases.json` changes only this one, in one order, to `right`.

The other three files get no follow-up: a rule for any of them would have to loosen a check for a single file.
