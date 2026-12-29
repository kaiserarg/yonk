# Five conflicts without a ticket, looked at one by one

[README.md](README.md) lists 7 files under "Different words of one statement" and "Single cases" with no ticket. The 2 home-assistant tests were yonk-cw5k9.37, which is built. This page sorts the other 5.

**All 5 have one result that keeps both edits, and Yonk leaves all 5 in conflict today, in both side orders.** None of them is a real disagreement. Each has its own cause, so there are five narrow rules under [Follow-ups](#follow-ups).

Tested with public main 9f91412c99, which includes yonk-cw5k9.52. No wrong clean merge was found.

| File | ours into theirs, theirs into ours | One result keeps both? | What stops Yonk | Rule |
|---|---|---|---|---|
| calcom/cal.com c9718fab68 `packages/features/bookings/lib/payment/handleNoShowFee.test.ts` | conflict, conflict | yes | One side also re-indented an unchanged line above the shared statement | [1](#rule-1) |
| getsentry/sentry c5f7fbb2ed `src/sentry/dashboards/endpoints/organization_dashboard_details.py` | conflict, conflict | yes | An `if` condition changed directly above a call that got a new argument | [2](#rule-2) |
| calcom/cal.com fb53fa4c30 `apps/web/modules/insights/views/insights-call-history-view.tsx` | conflict, conflict | yes | The parser rejects `&t` in a JSX attribute string | [3](#rule-3) |
| calcom/cal.com 55ee17465b `apps/web/public/static/locales/en/common.json` | conflict, conflict | yes | One side adds two keys that the file already has | [4](#rule-4) |
| continuedev/continue 49754406b3 `src/index.ts` | conflict, conflict | yes | `</` inside a string and a template literal is taken for JSX | [5](#rule-5) |

## How this was checked

- `replay.py --show` gave the three versions and Yonk's result in both orders. "Ours" and "theirs" are the first and second parent.
- The result that keeps both edits was written by hand for each file. All 5 are byte for byte a rival's result that `cases.json` already marks `right`.
- Each cause was tested by removing only that cause from the real versions. All 5 then merge clean in both orders, with both edits kept.
- No merged result was compiled or run, and no rule was built.

## The files

### `handleNoShowFee.test.ts` (c9718fab68)

- **Ours** turns four arrow functions in mocks into `function() { return ...; }`.
- **Theirs** renames the property `PaymentService` to `BuildPaymentService`, where it is defined and where it is used, and indents two lines deeper.
- **Two conflicts.** The first is one line, the second is two lines: an unchanged `const` that theirs only indented, then the statement both sides edited.
- **Cause:** `same_statement.rs` merges a conflict only if it is one line in the base. `whitespace.rs` can undo the indentation, but hands its result only to `statements.rs`, which refuses two edits of one line.
- **Test:** with the old indentation on the `const` line alone, both conflicts go away. The result has the same code as the right one.

### `organization_dashboard_details.py` (c5f7fbb2ed)

- **Ours** computes `revision_source` before the `try` and passes it to `create_for_dashboard` as a new keyword argument, `source=`.
- **Theirs** removes the tombstone code. In the lines above that call it changes the `with` line, and drops `isinstance(dashboard, Dashboard)` from the `if`.
- **Why both fit:** theirs kept the call unchanged under its new condition. The new argument uses only a name that ours sets itself.
- **Cause:** the `if` line touches the call. The rule for a condition and its body in `statements.rs` allows only changed literals in the body. It also refuses a body that uses a value the condition tests, and this call uses `dashboard` and `snapshot`.
- **Test:** with the old `if` line in theirs, the file merges clean, `with` change included. Writing ours' call on one line does not help.

### `insights-call-history-view.tsx` (fb53fa4c30)

- **Ours** changes the path of one import. **Theirs** only ran a formatter.
- **Exact syntax:** `href="/workflow/new?action=calAi&templateWorkflowId=wf-11"`, line 377 in base and ours, 321 in theirs. It is valid TSX.
- **Cause:** in a quoted JSX attribute, tree-sitter accepts `&` only before a character that is neither a letter nor `#`, or as a full reference such as `&amp;`. So `"?a=1&b=2"` fails, with either quote and in `.jsx` too. `"?a=1& b=2"` and `{"?a=1&b=2"}` parse.
- **yonk-cw5k9.52 did not fix it.** It covers `&` in JSX text. `jsx_text.rs` accepts its second parse only when every `&` it replaced is in `jsx_text`.
- **Test:** with `&amp;` in all three versions, Yonk's existing rules merge the file to the right result. No import or formatter rule is missing.

### `common.json` (55ee17465b)

- **Ours** adds 31 keys and **theirs** adds 3 others. 29 of ours and all 3 of theirs go to the same place near the end.
- **Cause:** two of ours, `per_month` and `payment_successful`, are already in the file with slightly different text. `json.rs` accepts a repeated key only if all copies are in the base, so it gives up on the whole file and the line merge conflicts.
- **Why both fit:** theirs does not touch either key. A parser that takes the last copy reads the same text from the merge as from ours. The repeat is a slip in ours, not something the merge causes.
- **Test:** without the two repeated lines the file merges clean. The 19 keys that the base already repeats do no harm.

### `index.ts` (49754406b3)

- **Theirs** replaces three checks with one call of `validateFlags`. **Ours** adds Sentry calls elsewhere, and removes one of two blank lines between two of those checks.
- **Cause:** `whitespace.rs` already lets a blank-line edit give way to a rewrite. It is skipped for the whole unit because `may_hold_jsx` finds `</` in it: once in an option's help string, once in a template literal. Neither is JSX.
- **Test:** without both `</` the file merges to the right result, apart from the order of the two new imports. Removing only one of them is not enough.

<a id="follow-ups"></a>
## Follow-ups

For every rule: replay the file in both side orders, read a result that needs a check, and test each "must stay a conflict" case.

<a id="rule-1"></a>
### 1: [P2] TypeScript: undo a whitespace-only line before merging one statement word by word

- **Files:** `handleNoShowFee.test.ts` (c9718fab68).
- **Rule:** When `same_statement` declines, try it again on the versions from `whitespace::undo_touching`, as `statements` already does.
- **Must stay a conflict:** A second line with any changed word. The same word changed on both sides. A unit that one side moved into or out of a block. Python, where indentation has meaning. JSX, templates and strings that span lines.
- **Touches:** `crates/yonk-core/src/merge.rs`, tests.

<a id="rule-2"></a>
### 2: [P3] Python: keep a new keyword argument when the other side changes the `if` above the call

- **Files:** `organization_dashboard_details.py` (c5f7fbb2ed).
- **Rule:** Extend the condition-and-body rule. One side drops a term from an `and` condition. The other only adds keyword arguments to a call in the body, each a literal or a plain name that its own new code sets.
- **Must stay a conflict:** A new argument that reads a value or name from the old or new condition, or anything the other side changed. A condition that is negated, replaced or given a new term. Any other change to the call, or a call changed on both sides. `*args` and `**kwargs`. An `else` or `elif` that either side changed. A statement moved into or out of the block.
- **Touches:** `crates/yonk-core/src/merge/statements.rs`, tests.
- **Notes:** The riskiest of the five, for one file. Today's rule refuses a body that uses a tested value on purpose. Relax that only for the part of the call that did not change.

<a id="rule-3"></a>
### 3: [P2] Parse `.tsx` and `.jsx` files with a bare `&` in a JSX attribute string

- **Files:** `insights-call-history-view.tsx` (fb53fa4c30). Any file with a link like `href="/x?a=1&b=2"` has the same problem.
- **Rule:** Extend the second parse of yonk-cw5k9.52 to a bare `&` inside a quoted JSX attribute value. Accept it only if the new tree has no error and each replaced `&` is in JSX text or in such a string.
- **Must stay a conflict:** The same attribute changed on both sides. A file with any other syntax error stays a line merge. `&` and `&amp;` stay different text, and all text comes from the original source.
- **Touches:** `crates/yonk-core/src/parse/jsx_text.rs`, tests.

<a id="rule-4"></a>
### 4: [P3] JSON config: accept a key that one side repeats when the other side leaves it alone

- **Files:** `common.json` (55ee17465b).
- **Rule:** In `merge_config`, when one side adds another copy of a key and the other side keeps every base copy unchanged and in place, keep all copies as the first side has them, in its order. Merge the other keys as today.
- **Must stay a conflict:** A repeated key that the other side edits, removes, moves or adds. New copies on both sides. Two spellings of one key. `package.json` and lockfiles.
- **Touches:** `crates/yonk-core/src/structured/json.rs`, tests. `a_touched_duplicate_stays_as_today` in `json_old_duplicate_key.rs` pins today's behaviour for some of these shapes and has to change with it.
- **Notes:** Git already merges such a file clean when the two sides add their keys in different places. Say on stderr that the key is there twice.

<a id="rule-5"></a>
### 5: [P2] TypeScript: do not take `</` in a string for JSX when the file parsed as plain TypeScript

- **Files:** `index.ts` (49754406b3).
- **Rule:** Skip the `may_hold_jsx` check when all three versions of a `.ts` file parsed with the TypeScript grammar, which has no JSX.
- **Must stay a conflict:** A `.ts` file that parsed only on the second try, as TSX: keep today's check there. Do not look for strings by quotes instead, since an apostrophe in JSX text would hide a real `</p>`. A blank line inside a template literal. A blank-line edit on a side that also changed code in the replaced region.
- **Touches:** `crates/yonk-core/src/merge/whitespace.rs`, and `merge.rs` to pass on which grammar was used; tests.
