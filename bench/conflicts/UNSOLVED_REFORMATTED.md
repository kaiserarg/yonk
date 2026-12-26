# Five cal.com files where a side reformatted the code, looked at one by one

[README.md](README.md) lists these files under yonk-cw5k9.30 and yonk-cw5k9.31. Both are built, and Yonk still leaves the files in conflict.

**All 5 have one result that keeps both edits, and Yonk leaves all 5 in conflict today, in both side orders.** No side disagrees with the other. Six causes stop Yonk, and three of the files have more than one. There is a rule for each cause under [Follow-ups](#follow-ups).

Tested with public main 11bca26, which is newer than f1c1b1a1. No wrong clean merge was found.

| File in calcom/cal.com | ours into theirs, theirs into ours | One result keeps both? | Check in `reflowed.rs` that declines | Rules it needs |
|---|---|---|---|---|
| fb53fa4c30 `apps/web/modules/ee/workflows/components/WorkflowStepContainer.tsx` | conflict, conflict (6 blocks) | yes | `repunctuated`: neither side counts as the formatter. Then `apart` in `both_edited` | [1](#rule-1) and [2](#rule-2) |
| fb53fa4c30 `apps/web/modules/shell/navigation/NavigationItem.tsx` | conflict, conflict (1 block) | yes | `added_statements`, called from `apply` in `finish` | [3](#rule-3) |
| 0abdfbd4bc `apps/web/modules/bookings/components/BookingDetailsSheet.tsx` | conflict, conflict (3 blocks) | yes | `repunctuated`, then `apart`, in two functions. In `WhoSection` also the shared names | [1](#rule-1), [2](#rule-2) and [5](#rule-5) |
| d6a5d430af `apps/web/modules/event-types/components/tabs/setup/EventSetupTab.tsx` | conflict, conflict (1 block) | yes | `repunctuated`, then the shared names and `apart` in `both_edited` | [5](#rule-5) |
| 83c9ab4ef9 `packages/features/booking-audit/client/components/BookingHistory.tsx` | conflict, conflict (5 blocks) | yes | Three different ones, see [below](#booking-history) | [3](#rule-3), [4](#rule-4), [5](#rule-5) and [6](#rule-6) |

## How this was checked

- `replay.py --show` gave the three versions and Yonk's result in both orders. "Ours" and "theirs" are the first and second parent.
- The declining check comes from a copy of `reflowed.rs`, outside this repository, that printed every early exit.
- The result that keeps both edits was written by hand for each file. "One result" means one code: where only line breaks could differ, either layout is right.
- Each cause was tested by removing it from the real versions. With all causes of a file removed, it merges clean in both orders. The result was compared token by token with the one written by hand, and differs only in what the test itself had changed.
- No merged result was compiled or run, and no rule was built.

## The files

### `WorkflowStepContainer.tsx` (fb53fa4c30)

- **Ours** adds `{ shouldDirty: true }` as the last argument of 17 `setValue` calls.
- **Theirs** only ran a formatter.
- **Why both fit:** theirs changes no code, so the result is theirs with the 17 arguments.
- **Cause 1:** `repunctuated` does not see theirs as a pure formatter, for three reasons. An indented line break in JSX text moved. Line breaks inside a `${...}` of a template moved. The parentheses around `<li>` after `&&` went away.
- **Cause 2:** in 6 of the calls the new argument is on a line of its own. `apply` writes an edit with a line break only if it is a whole statement. These 6 calls are the 6 conflicts.
- **Test:** all 16 combinations of the four differences were tried. The file merges clean only when all four are gone.

### `NavigationItem.tsx` (fb53fa4c30)

- **Ours** adds a branch for menu entries without a link, moves the shared content into a constant, and adds `target` to the link. It also ran the formatter.
- **Theirs** only ran the same formatter. The conflict is in `MobileNavigationMoreItem`.
- **Why both fit:** theirs changes no code. The result is ours, plus one line break that only theirs removed.
- **Cause:** `finish` takes theirs as the formatter and writes ours' edits into it. The new button and the changed link span lines and are not statements, so `added_statements` declines. The effort is not needed: ours already has the new layout.
- **Test:** the file merges clean when the new branch of the `? :` has no line break at all: none inside the new button and link, and none between them and the parentheses around them. Joining only the lines inside the two elements still leaves the conflict, and so does doing only one of the two. The new constant can stay as it is.

### `BookingDetailsSheet.tsx` (0abdfbd4bc)

- **Ours** shows the time zone by its local name, and an attendee's phone number.
- **Theirs** adds keyboard shortcuts elsewhere, runs a formatter, and sorts the class names.
- **`DisplayTimestamp`, 2 conflicts.** Theirs only moved line breaks. One is at the end of the JSX text ` (`, which changes nothing on the page, but `repunctuated` compares the text byte for byte. **Test:** with that one line break undone, both conflicts go away.
- **`WhoSection`, 1 conflict.** Two causes:
  - Theirs sorted the class names of the two `<p>` around the new element. That counts as an edit right beside ours. The names check also declines, because ours' new `<p>` has the same class string that theirs sorted.
  - The new element is on lines of its own, and is not a statement.
- **Test:** the function merges clean when theirs' class names are unsorted and the new element has no line break. Either one alone is not enough.

### `EventSetupTab.tsx` (d6a5d430af)

- **Ours** adds a checkbox and the duration 40, replaces `<>{t("minutes")}</>` with `t("minutes")`, tidies the imports, and sorts class names in 5 strings.
- **Theirs** wraps the location block in a `<Tooltip>`, so the block is indented deeper, and adds a condition and a component to it.
- **Why both fit:** in that block ours changed one thing, the order of the words in one class string. Theirs kept that string.
- **Cause:** the string is inside the code that theirs wrapped, so no unchanged element lies between the two edits. Elsewhere in the function both sides also use `formMethods` and `t` in new code, so the names check would decline too.
- **Test:** with that one string unsorted in ours, the file merges clean. The result then lacks only the new order in that string.

<a id="booking-history"></a>
### `BookingHistory.tsx` (83c9ab4ef9)

- **Ours** makes a column wider in 5 class strings, lets long lines wrap in the JSON view, and extends the search. It also ran a formatter that keeps 4 spaces.
- **Theirs** hides the details of an entry that has an error, and ran a formatter that indents by 2 spaces.
- **Why both fit:** no edit of one side touches a token that the other changed. Their equal import blocks and the search merge already.

| Function | What declines | Cause |
|---|---|---|
| `BookingLogsFilters`, `ActionTitle`, `BookingHistory` | `merge`: both sides have the base's code | Both sides only moved line breaks, in two ways |
| `JsonViewer` | `Code::read`: the base does not parse | The unit starts with the `}` that ends the interface above it |
| `BookingLogsTimeline` | `repunctuated`, then the `layout` test in `both_edited`: both sides are `Reflowed` | Three causes: both sides moved line breaks, both dropped the same two pairs of parentheses, and ours' class strings are inside code that theirs put a condition around |

- **The two pairs of parentheses** are a cause of their own. One pair is around the `<div>` after `!isLast &&`. The other is around the call `log.displayFields.map(...)`, a branch of `? :`, so it is not around JSX and [rule 1](#rule-1) does not cover it. Each dropped pair is an edit at the same place on both sides, so `apart` declines.
- **Test of the parentheses:** with every other cause removed from ours, dropping either pair in ours brings back 1 conflict, in both orders. In a second test, ours kept its real layout and only its class strings were put back:
  - with only the JSX pair removed from the base, as rule 1 would do, `repunctuated` and `both_edited` still decline;
  - with both pairs removed from the base, as [rule 6](#rule-6) would do, ours has the base's code. `merge` then calls `finish`, and only `added_statements` declines, which is the cause of [rule 3](#rule-3).
- **Test of the whole file:** three changes together make it merge clean: ours without its line breaks and dropped parentheses, ours without the 5 class strings, and the interface on one line in all versions. With the class strings back, or the interface back as it was, one conflict remains.
- **Take care with the layout.** Writing theirs' edits into ours' 4-space text gives one function with 4 spaces in a file with 2. `untouched_lines_kept` in `validate.rs` then rejects the whole file, because it counts equal lines with their indentation. The result written by hand, in theirs' layout, passes that count.

<a id="follow-ups"></a>
## Follow-ups

For every rule: replay its files in both side orders, read a result that needs a check, and test each "must stay a conflict" case. Rules 1 to 4 and 6 need only `reflowed.rs`. Rule 5 needs `merge.rs`.

| File | Clears when these are built |
|---|---|
| `NavigationItem.tsx` | 3 |
| `EventSetupTab.tsx` | 5 |
| `WorkflowStepContainer.tsx` | 1 and 2 |
| `BookingDetailsSheet.tsx` | 1, 2 and 5 |
| `BookingHistory.tsx` | 3, 4, 5 and 6 |

<a id="rule-1"></a>
### 1: [P2] TypeScript: more changes that a formatter may make without editing the code

- **Files:** `WorkflowStepContainer.tsx` (fb53fa4c30), `BookingDetailsSheet.tsx` (0abdfbd4bc).
- **Rule:** When looking for the side that only formatted, also ignore three things:
  - white space in JSX text that JSX drops: a line break with the blanks around it, at the start or end of the text, or between two words where it reads as one space;
  - white space between tokens inside `${...}` of a template;
  - parentheses around JSX alone, as the right side of `&&` or a branch of `? :`.
- **Must stay a conflict:** JSX text that gains or loses a space on the page, as when `a {b}` becomes `a` and `{b}` on two lines. Any blank other than space, tab and line break, such as a no-break space. `{" "}` added or removed. White space in a template outside `${...}`. Parentheses with a comment in them, or around anything but JSX, unless both sides removed the same pair ([rule 6](#rule-6)). An edit that touches the changed text, template or parentheses.
- **Touches:** `crates/yonk-core/src/merge/reflowed.rs`, tests.

<a id="rule-2"></a>
### 2: [P2] TypeScript: write a new argument or JSX element that spans lines into reformatted code

- **Files:** `WorkflowStepContainer.tsx` (fb53fa4c30), `BookingDetailsSheet.tsx` (0abdfbd4bc).
- **Rule:** `apply` accepts two more edits with a line break, when the other side is a pure formatter:
  - whole new arguments of a call: put them on the line of the argument before them, with one space where a line break was;
  - a whole new JSX child on lines of its own, between two elements that are on lines of their own: indent it as `added_statements` does.
- **Must stay a conflict:** New code with a comment, or with a string, template or JSX text that spans lines. A new argument that holds a function body. A new JSX child next to text, where a line break can be a space. An edit that replaces code instead of adding it. A place where the formatter's side also changed code.
- **Depends on:** rule 1 for the first file, rules 1 and 5 for the whole second file.
- **Touches:** `crates/yonk-core/src/merge/reflowed.rs`, tests.

<a id="rule-3"></a>
### 3: [P2] TypeScript: merge the layout when both sides reformatted the code

- **Files:** `NavigationItem.tsx` (fb53fa4c30), `BookingHistory.tsx` (83c9ab4ef9).
- **Rule:** When one side has the base's code and only another layout, the other side's code is the result, and only the white space is left to merge. Do that for each gap between two tokens that both sides kept: take the side that changed it. If both changed it, take the side that changed the indentation step of the unit, else ours. If neither side changed any code, the same rule applies.
- **Must stay a conflict:** Code changed on both sides: that is for `both_edited`. A gap where a line break changes the meaning (`risky`), as after `return`. White space in a string, a template or a comment. A result that mixes two indentation steps.
- **Notes:** The result must be the editor's code when it is parsed again, as `finish` already checks. See the note on `untouched_lines_kept` [above](#booking-history).
- **Touches:** `crates/yonk-core/src/merge/reflowed.rs`, tests.

<a id="rule-4"></a>
### 4: [P3] TypeScript: read a unit that starts with the closing brace of the type above it

- **Files:** `BookingHistory.tsx` (83c9ab4ef9), function `JsonViewer`.
- **Rule:** When a unit starts with a lone `}` and does not parse, try it once more with `interface _ {` in front, and take that line away again at the end. `reflowed.rs` already wraps a method in a class this way.
- **Must stay a conflict:** A unit that starts with the `}` in one version but not in all three. A unit with any other syntax error. An edit that touches the brace. A brace that ends a class or a function.
- **Depends on:** nothing for `JsonViewer`. The whole file also needs rules 3, 5 and 6.
- **Touches:** `crates/yonk-core/src/merge/reflowed.rs`, tests.

<a id="rule-5"></a>
### 5: [P2] TypeScript: keep a changed class string inside JSX that the other side wrapped or edited

- **Files:** `EventSetupTab.tsx` (d6a5d430af), `BookingDetailsSheet.tsx` (0abdfbd4bc), `BookingHistory.tsx` (83c9ab4ef9).
- **Rule:** Look for edits that replace one plain string with another in `className="..."`, or as a direct argument of `classNames(...)` in a `className`. If the other side still has the old string in the same attribute of the same element, set the edit aside: put the old string back, merge as today, then write the new string into the merged text. This tested well by hand on `EventSetupTab.tsx`.
- **Must stay a conflict:** The same string changed on both sides. An attribute that the other side changed, or an element that it removed or copied. An element that cannot be told from another one in the merged text: the same tag, attributes and string twice, unless each has the same edit. A template or a condition instead of a plain string. A string in any other attribute or call, where it can be a key or a value that code compares.
- **Notes:** The new string is written as its author wrote it. The rule never sorts class names, and does not assume that their order has no meaning.
- **Touches:** a new module `crates/yonk-core/src/merge/class_strings.rs`, and **`crates/yonk-core/src/merge.rs`**, which has to declare it and run the merge again on the changed versions; tests.

<a id="rule-6"></a>
### 6: [P2] TypeScript: count parentheses once when both sides removed the same pair

- **Files:** `BookingHistory.tsx` (83c9ab4ef9), function `BookingLogsTimeline`.
- **Rule:** Before looking for the side that only formatted, find each pair of parentheses in the base that is a whole branch of `? :`, or the whole right side of `&&`, and that both sides removed. Take it out of the base too, then go on as today. The code inside the pair, and the rest of that `? :` or `&&`, must be the same in all three versions. Without the pair, the base must parse to the same tree but for the node of the parentheses.
- **Must stay a conflict:** A pair that only one side removed is still an edit of that side, as today. Parentheses in any other place, such as `(a?.b).c`, `(a + b) * c` or an arrow function's `({})`. A pair that groups, as in `a && (b || c)`. A pair with a comment in it. A pair with code inside that either side changed. A pair that cannot be told from another one because the same code is there twice.
- **Depends on:** nothing for the rule itself. In this file it needs rule 5 first, because ours changed a class string inside the `.map(...)` pair, and rule 3 after it, to merge the two layouts. Rule 1 is not needed here: this rule also covers the pair around JSX.
- **Touches:** `crates/yonk-core/src/merge/reflowed.rs`, tests.
