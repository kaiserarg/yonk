# The 48 conflicts Yonk leaves in home-assistant, vscode and supabase

The benchmark run `bench/runs/20261225T134119Z-agent-prs-pairs-5-repos` added 67 files that git leaves in conflict, from three repositories. Yonk cleared 19 of them. This page lists the other 48, says which have one result both authors would accept, names the open ticket where there is one, and drafts a ticket for what is left. It uses the kinds and letters of [UNSOLVED.md](UNSOLVED.md), which sorts the older 188.

**36 of the 48 have one right answer, and 12 must stay conflicts.** 34 of the 36 can be merged from the text. The other two need more than the merge driver sees: `AiAssistantDropdown.tsx` needs branch history, and git calls no driver for the deleted `copilot-instructions.md`.

- **Open tickets already name or cover 18 of the 36:** yonk-uw5mj all 12 `.mdx` files, and yonk-cw5k9.36, .37 and .38 two files each. The drafts below hold only what those tickets leave.
- **The largest kind is 10 supabase blog posts (W2)**, all from one pair of PRs. Yonk does not merge `.mdx` at all today; yonk-uw5mj is open for that.
- **The next is items added to one list or object (A1), 6 files.** Three of these are the same menu, from three PRs that each add an entry.
- **Yonk 0b1b45c8d1 (public main) clears none of the 48**, in either side order, so none is left out.
- **The open branches do not help either.** yonk-cw5k9.14, .21 and .32, merged onto that commit, also clear none.
- **No wrong clean merge by Yonk was found** in these 48 files. Mergiraf makes four, listed [below](#must-not-copy).

## Totals

| Kind | What it is | Files | Verdict | Ticket |
|---|---|--:|---|---|
| W2 | Prose lines: one side links words, the other changes a URL | 10 | one answer | yonk-uw5mj (open) for `.mdx`; [draft](#bead-w2) for the link rule |
| A1 | Each side adds a different named item to one list or object | 6 | one answer | yonk-cw5k9.36 (open) for `chatInputWindowService.ts`; [draft](#bead-a1) for the other 5 |
| E1 | Python and TypeScript edits that touch but change different lines | 5 | one answer | yonk-cw5k9.36 (open) for `quickInputTreeController.ts`; yonk-cw5k9.37 (open) for the two config-entry tests; [draft](#bead-e1) for the 2 `bluetti_modbus` files |
| I1 | TypeScript imports: one side rewrites every path to `@/`, the other adds or removes imports | 3 | one answer | yonk-cw5k9.32 (open) leaves them, [draft](#bead-i1) |
| I2 | Python imports: each side adds a different one at the same place | 2 | one answer | yonk-cw5k9.38 (open), both files |
| M1 | One side moves code inside a function, the other edits it | 2 | one answer | yonk-cw5k9.14 (open) leaves them, [draft](#bead-m1) |
| S1 | One side holds every change of the other and did more | 2 | one answer | yonk-uw5mj (open) for `.mdx`; yonk-cw5k9.9 (on main) leaves both; [draft](#bead-s1) |
| W3 | Different sentences or words of one prose line | 2 | one answer | yonk-uw5mj (open) for `.mdx`; [draft](#bead-w3) for the sentence rule |
| E2 | Both sides edit different places and one also reformats | 2 | one answer | yonk-cw5k9.31 (on main) leaves both |
| L1 | Plain-text lists: each side adds its own block | 1 | one answer | yonk-cw5k9.21 (open) leaves it |
| O1 | One answer, single case | 1 | one answer | - |
| R5 | Both sides rewrote the same code | 6 | leave it | - |
| R1 | Two different version numbers for one thing | 2 | leave it | - |
| R6 | One side deleted code that the other side changed | 2 | leave it | - |
| R2 | The same number used for two different things | 1 | leave it | - |
| R7 | Both sides added the same thing in two ways | 1 | leave it | - |
| all | | 48 | | |

W2, W3, I1, I2, M1 and E2 are new letters. The others mean what they mean in UNSOLVED.md.

## How each file was judged

- The 34 merges were rebuilt with `bench/runs/agent_pairs_replay.py prepare` and the run's `corpus.toml`. No commit was missing and every merge base matched.
- Base, ours and theirs of every conflict were read. "Ours" and "theirs" are the first and second parent. A file gets the verdict of its hardest conflict.
- The replay ran `git merge` with Yonk as the driver, in both side orders.
- The run's `checks.json` has a verdict on a rival's result for 16 of the 48 files, and those were read first.
- For all 48, both branches were searched for a commit that holds the other side's exact file (kind H1). Only the two version bumps in R1 match. H1's guard rejects them: `requirements_all.txt` conflicts in the same merges and does not match.
- What yonk-cw5k9.36, .37, .38 and yonk-uw5mj cover comes from the review of this page. The tickets themselves could not be read where it was written.
- "One answer" is a reading, not a test run: no merged result was compiled.

## Ticket drafts

Each draft has parent `yonk-cw5k9` and holds only what the [open tickets](#open-tickets) leave. The `.mdx` files stay listed, because they need a rule here on top of the route from yonk-uw5mj. Acceptance for each: replay the listed files in both side orders, read each clean result by hand, and test every "must stay a conflict" case.

<a id="bead-w2"></a>
### W2: [P1] Markdown: merge a line where one side adds links and the other changes URLs

- **Files:** the 10 under [W2](#files-w2).
- **Rule:** Read a line as its visible text plus its links. When neither side changes the visible text, keep it, and merge the links one by one: links one side adds, and URLs one side changes.
- **Must stay a conflict:** Any changed visible word. The same URL changed on both sides. Two new links on overlapping words. Anything inside code, JSX tags or `{ }` in MDX.
- **Depends on:** yonk-uw5mj, which routes `*.mdx`. Replay the 10 files again once it lands.
- **Notes:** In all 10 files a word-by-word merge has no conflict: ours only wraps words in `[ ](/docs/...)`, theirs only edits URLs.

<a id="bead-a1"></a>
### A1: [P1] Keep both when each side adds a different item at one place in a list or JSON array

- **Files:** 5 of the 6 under [A1](#files-a1): the three `NavigationMenu.constants.ts`, `authors.json` and `vistapool/__init__.py`.
- **Rule:** Keep both items, ours first, when the list holds only plain names or objects, and every object has the same identifying key (`name`, `url`, `author_id`) with a different value. This covers items in the middle of a list, lists nested in an object, and JSON arrays.
- **Must stay a conflict:** The same key value on both sides with different content. An item one side removes or moves. Lists with a spread, a call or bare numbers and strings, where position can matter.
- **Notes:** `list_append.rs` only merges items added at the end of a top-level list. In the menu files git's conflict starts and ends in the middle of an entry, so merge whole entries, not lines.

<a id="bead-e1"></a>
### E1: [P2] Python: merge keyword arguments of one call by name, and a renamed attribute beside a new statement

- **Files:** the 2 `bluetti_modbus` files under [E1](#files-e1).
- **Rule:** Two narrow rules. (1) Merge the keyword arguments of one call by name (`__init__.py`). (2) A statement where one side only renames an attribute, next to a statement the other side adds: keep both (`coordinator.py`).
- **Must stay a conflict:** The same argument changed on both sides. Positional arguments, `*args` and `**kwargs`. For (2): a rename that does not reach every use in the merged file, including new code of the other side, or an old name that is still defined.
- **Notes:** `__init__.py` also needs the import rule of yonk-cw5k9.38, so it clears only when both are built. Check yonk-cw5k9.36 and .37 first: they cover the other three E1 files, and may share code with these rules.

<a id="bead-i1"></a>
### I1: [P2] TypeScript imports: merge when one side only puts `@/` before its import paths

- **Files:** the 3 under [I1](#files-i1).
- **Rule:** When every path one side changed is the old path with the same prefix added (`lib/x` to `@/lib/x`), treat both spellings as one module. Then merge the statements, and the names inside `{ }`, as a set. An import both sides add is kept once, in the new spelling.
- **Must stay a conflict:** Any changed path that is not prefix plus old path, since the folder may have moved. Two imports that bind one name from different modules. A removed import whose name the merged file still uses.
- **Notes:** yonk-cw5k9.32 declines because a new import may come from a moved folder. Here the repository's `tsconfig.json` maps `components/*` and `@/components/*` to the same folder. Build this after yonk-cw5k9.32: it is the same module, `import_edits.rs`.

<a id="bead-m1"></a>
### M1: [P3] Apply an edit to code the other side moved inside the same function

- **Files:** the 2 under [M1](#files-m1).
- **Rule:** When one side moves a statement within a function and the other changes it, or adds a statement next to it, make that edit at the new place, or keep the added statement where it was.
- **Must stay a conflict:** Moved code that is there twice. An edit to a line the mover also changed. An added statement that uses a name the move takes out of reach. Any doubt about which statement was moved.
- **Notes:** yonk-cw5k9.14 handles code moved into a new helper, not this. In `chat_log.py` ours also splits the block, and Mergiraf's result there was read as right. This is the riskiest draft here.

<a id="bead-s1"></a>
### S1: [P2] Take the side that already holds every change of the other, in Markdown and in `yonk resolve`

- **Files:** the 2 under [S1](#files-s1).
- **Rule:** Two parts. (1) Use the same-edit check of yonk-cw5k9.9 for Markdown, and so for MDX; it gives theirs for `self-hosting.mdx`. (2) In `yonk resolve`, take the longer side when no commit of the shorter side's branch ever had the extra lines, so it cannot have removed them; this gives ours for `AiAssistantDropdown.tsx`.
- **Must stay a conflict:** `AiAssistantDropdown.tsx` in the merge driver, which sees no history (`longer_insert_in_body` in `same_edit.rs`). In `yonk resolve`, any case where the shorter side once had one of the extra lines. Any change of the shorter side that the longer one lacks.
- **Depends on:** yonk-uw5mj for part 1, since `self-hosting.mdx` needs its `*.mdx` route. Part 2 does not depend on it.

<a id="bead-w3"></a>
### W3: [P3] Markdown: merge a paragraph line sentence by sentence

- **Files:** the 2 under [W3](#files-w3).
- **Rule:** When both sides change one long line, split it into sentences and merge those. Inside one sentence, allow it only when one side changed nothing but blanks (`OAuth2.0` to `OAuth 2.0`).
- **Must stay a conflict:** Two changes to the words of one sentence (R4 in UNSOLVED.md). Neighbouring sentences both changed. A sentence one side moves, splits or joins. Text inside code.
- **Depends on:** yonk-uw5mj, for the OAuth guide. `AGENT_HOST_SESSIONS_PROVIDER.md` is plain Markdown and does not need it.
- **Notes:** `docs/security.md` (O1 in UNSOLVED.md) is the same shape. Two sentences can still contradict each other, so this stays behind W2.

<a id="open-tickets"></a>
### Open tickets to extend

These need no new ticket. The cases below are worth adding to the ones that are open.

| Ticket | Files here | Add to the ticket |
|---|---|---|
| yonk-cw5k9.36 | `chatInputWindowService.ts` (A1), `quickInputTreeController.ts` (E1) | Must stay a conflict: two new object keys when a spread follows them; a key both sides add with different values; a renamed method whose old name is still defined, or still used anywhere in the merged file. `beside_statement.rs` refuses a call of another function on purpose, since `lock()` made `unlock()` looks the same. |
| yonk-cw5k9.37 | `test_config_entry_flow.py`, `test_config_entries.py` (E1) | Must stay a conflict: one argument changed on both sides; a comment added to the line the other side removes; positional arguments, `*args` and `**kwargs`. |
| yonk-cw5k9.38 | `lyric/conftest.py`, `nightscout/test_sensor.py` (I2) | `bluetti_modbus/__init__.py` (E1) needs this rule too, for its first conflict. Must stay a conflict: one name bound to two different things; a name one side removes and the other starts to use; `from x import *`; imports inside `try` or `if`; `# isort: skip`. |
| yonk-uw5mj | all 12 `.mdx` files: 10 in W2, `self-hosting.mdx` (S1), the OAuth guide (W3) | Nothing. The W2 and W3 drafts and part 1 of S1 build on it. |

### Other kinds without a draft

- **E2** is what yonk-cw5k9.31 is for. It is on main and leaves both files in conflict, on purpose: see [E2](#files-e2).
- **L1** has one file. Add it to yonk-cw5k9.21: two package blocks added at the same place under different comment headings.
- **O1** is a single case.

<a id="must-not-copy"></a>
## What must stay a conflict

**The 12 files under R1, R2, R5, R6 and R7.** Two need a word of explanation:

- The three `nws` files look easy, because theirs removes every line that ours changed. Still leave them. Ours swaps `ATTR_LATITUDE` for `EntityStateAttribute.LATITUDE`. If that swap had changed the value, taking theirs would lose a fix without a word.
- The two manifests hold two versions of one package. In 65e454b1bd Yonk already keeps the higher version in `requirements_all.txt`, which is generated from that manifest.

**Four clean results of Mergiraf are wrong.** The run's hand checks found that none of them compiles, so a new rule must not produce them:

| File | What Mergiraf writes |
|---|---|
| `terminalSuggestConfiguration.ts` (8417feef29) | the same index signature twice |
| `OrganizationCard.tsx` (33b1077624) | `PartnerIcon` imported twice, once per spelling |
| `OrganizationLayout.tsx` (33b1077624) | a use of `ButtonTooltip` without its import |
| `AiAssistantDropdown.tsx` (589b4ac164) | the property `extraDropdownItems` twice |

## Every file

<a id="files-w2"></a>
### W2: Prose lines: one side links words, the other changes a URL

10 files. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| supabase/supabase+pairs | 968bbeb537 | `apps/www/_blog/2021-07-02-supabase-beta-june-2021.mdx` | W2 | one answer | `.mdx`: yonk-uw5mj |
| supabase/supabase+pairs | 968bbeb537 | `apps/www/_blog/2022-06-07-beta-update-may-2022.mdx` | W2 | one answer | `.mdx`: yonk-uw5mj |
| supabase/supabase+pairs | 968bbeb537 | `apps/www/_blog/2022-07-05-beta-update-june-2022.mdx` | W2 | one answer | `.mdx`: yonk-uw5mj |
| supabase/supabase+pairs | 968bbeb537 | `apps/www/_blog/2022-11-02-supabase-beta-update-october-2022.mdx` | W2 | one answer | `.mdx`: yonk-uw5mj |
| supabase/supabase+pairs | 968bbeb537 | `apps/www/_blog/2022-12-07-supabase-beta-november-2022.mdx` | W2 | one answer | `.mdx`: yonk-uw5mj |
| supabase/supabase+pairs | 968bbeb537 | `apps/www/_blog/2023-04-08-supabase-beta-update-march-2023.mdx` | W2 | one answer | `.mdx`: yonk-uw5mj |
| supabase/supabase+pairs | 968bbeb537 | `apps/www/_blog/2023-07-06-supabase-beta-update-june-2023.mdx` | W2 | one answer | `.mdx`: yonk-uw5mj |
| supabase/supabase+pairs | 968bbeb537 | `apps/www/_blog/2023-10-04-beta-update-september-2023.mdx` | W2 | one answer | `.mdx`: yonk-uw5mj |
| supabase/supabase+pairs | 968bbeb537 | `apps/www/_blog/2026-08-24-enterprise-managed-auth-for-the-supabase-mcp-server.mdx` | W2 | one answer | `.mdx`: yonk-uw5mj |
| supabase/supabase+pairs | 968bbeb537 | `apps/www/_blog/2026-11-10-set-up-supabase-for-every-expo-environment-in-one-command.mdx` | W2 | one answer | `.mdx`: yonk-uw5mj |

<a id="files-a1"></a>
### A1: Each side adds a different named item to one list or object

6 files. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| home-assistant/core+pairs | d76006c9ba | `homeassistant/components/vistapool/__init__.py` | A1 | one answer | `Platform.NUMBER` and `Platform.LIGHT` in the middle of a one-line list |
| microsoft/vscode+pairs | 0394ef528b | `src/vs/workbench/contrib/chat/browser/chatInputWindow/chatInputWindowService.ts` | A1 | one answer | two window options; yonk-cw5k9.26 is on main and leaves it; yonk-cw5k9.36 |
| supabase/supabase+pairs | 02a4f3a20e | `apps/docs/components/Navigation/NavigationMenu/NavigationMenu.constants.ts` | A1 | one answer | menu entries with different `name` and `url` |
| supabase/supabase+pairs | 78fb0e2c63 | `apps/docs/components/Navigation/NavigationMenu/NavigationMenu.constants.ts` | A1 | one answer | menu entries, as in 02a4f3a20e |
| supabase/supabase+pairs | 7a7f882595 | `apps/docs/components/Navigation/NavigationMenu/NavigationMenu.constants.ts` | A1 | one answer | menu entries, as in 02a4f3a20e |
| supabase/supabase+pairs | 481a25ba75 | `apps/www/lib/authors.json` | A1 | one answer | JSON array of authors with different `author_id` |

<a id="files-e1"></a>
### E1: Python and TypeScript edits that touch but change different lines

5 files. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| home-assistant/core+pairs | af84e123fd | `homeassistant/components/bluetti_modbus/__init__.py` | E1 | one answer | keyword arguments of one call; also a Python import on each side; the import needs yonk-cw5k9.38 |
| home-assistant/core+pairs | c865cfd51f | `homeassistant/components/bluetti_modbus/coordinator.py` | E1 | one answer | ours renames `_device`, theirs adds the next assignment |
| home-assistant/core+pairs | cf2d96beb8 | `tests/helpers/test_config_entry_flow.py` | E1 | one answer | ours drops `data={}`, theirs adds a comment to the line above it, three times; yonk-cw5k9.37 |
| home-assistant/core+pairs | cf2d96beb8 | `tests/test_config_entries.py` | E1 | one answer | as in `test_config_entry_flow.py`, once; yonk-cw5k9.37 |
| microsoft/vscode+pairs | ce9c64e464 | `src/vs/platform/quickinput/browser/tree/quickInputTreeController.ts` | E1 | one answer | ours renames a method and its call, theirs adds the next call; yonk-cw5k9.36 |

<a id="files-i1"></a>
### I1: TypeScript imports: one side rewrites every path to `@/`, the other adds or removes imports

3 files. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| supabase/supabase+pairs | 33b1077624 | `apps/studio/components/interfaces/Organization/OrganizationCard.tsx` | I1 | one answer | both sides add `PartnerIcon`, under the two spellings; keep it once |
| supabase/supabase+pairs | 33b1077624 | `apps/studio/components/layouts/OrganizationLayout.tsx` | I1 | one answer | theirs adds two imports and removes one |
| supabase/supabase+pairs | 33b1077624 | `apps/studio/data/organizations/organizations-query.ts` | I1 | one answer | theirs removes the last use of an import ours rewrote |

<a id="files-i2"></a>
### I2: Python imports: each side adds a different one at the same place

2 files. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| home-assistant/core+pairs | 113024e4b8 | `tests/components/lyric/conftest.py` | I2 | one answer | `LyricRoom` and `LyricPriority` from one module; yonk-cw5k9.38 |
| home-assistant/core+pairs | 57528d63d6 | `tests/components/nightscout/test_sensor.py` | I2 | one answer | yonk-cw5k9.38 |

<a id="files-m1"></a>
### M1: One side moves code inside a function, the other edits it

2 files. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| home-assistant/core+pairs | 7e349f6867 | `homeassistant/components/conversation/chat_log.py` | M1 | one answer | ours moves the block up and splits it, theirs adds a condition to it |
| home-assistant/core+pairs | d852f935ed | `homeassistant/components/mpd/config_flow.py` | M1 | one answer | ours moves the disconnect into `finally`, theirs adds a call before it |

<a id="files-s1"></a>
### S1: One side holds every change of the other and did more

2 files. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| supabase/supabase+pairs | 7141b24116 | `apps/docs/content/guides/self-hosting.mdx` | S1 | one answer | theirs has all three heading changes of ours; `.mdx`: yonk-uw5mj |
| supabase/supabase+pairs | 589b4ac164 | `apps/studio/components/ui/AiAssistantDropdown.tsx` | S1 | one answer | needs branch history: theirs' commits never had the extra props |

<a id="files-w3"></a>
### W3: Different sentences or words of one prose line

2 files. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| microsoft/vscode+pairs | 613fe2ad5a | `src/vs/sessions/contrib/providers/agentHost/AGENT_HOST_SESSIONS_PROVIDER.md` | W3 | one answer | different sentences of one paragraph |
| supabase/supabase+pairs | 428984d206 | `apps/docs/content/guides/integrations/build-a-supabase-oauth-integration.mdx` | W3 | one answer | `OAuth2.0` spaced on one side, `full` removed on the other; `.mdx`: yonk-uw5mj |

<a id="files-e2"></a>
### E2: Both sides edit different places and one also reformats

2 files. Verdict: one answer.

Main `567e4b0b37`, with yonk-cw5k9.31, still leaves both in conflict: each was replayed with a real `git merge`, Yonk as the driver, in both side orders. In both files the two edits are in one statement or one tag, not in different places of the file. [reflowed_supabase.rs](../../crates/yonk-core/tests/reflowed_supabase.rs) holds both shapes.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| supabase/supabase+pairs | 877fe2b5e7 | `apps/studio/components/interfaces/Explorer/__tests__/hooks.test.tsx` | E2 | one answer | ours adds a mock, theirs removes one and re-wraps the list. Conflicts: both change the entries of one `vi.hoisted` statement |
| supabase/supabase+pairs | 507f144f50 | `apps/studio/components/ui/AIAssistantPanel/AssistantChat.tsx` | E2 | one answer | ours adds a wrapper and re-indents, theirs removes two props. Conflicts: both change the `AssistantChatForm` tag, which ours also moved into the new element |

<a id="files-l1"></a>
### L1: Plain-text lists: each side adds its own block

1 file. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| home-assistant/core+pairs | d2925f2190 | `requirements_all.txt` | L1 | one answer | also generated, by `gen_requirements_all.py`; the two blocks are in sorted order with ours first |

<a id="files-o1"></a>
### O1: One answer, single case

1 file. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| home-assistant/core+pairs | eb9b8d0cc9 | `.github/copilot-instructions.md` | O1 | one answer | generated file; ours deletes it and its generator, so the deletion stands |

<a id="files-r5"></a>
### R5: Both sides rewrote the same code

6 files. Verdict: leave it.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| home-assistant/core+pairs | 9d55e7ce4b | `homeassistant/components/nws/__init__.py` | R5 | leave it | ours renames two constants, theirs replaces the lines that use them with a helper |
| home-assistant/core+pairs | 9d55e7ce4b | `homeassistant/components/nws/config_flow.py` | R5 | leave it | as in `__init__.py` |
| home-assistant/core+pairs | 9d55e7ce4b | `homeassistant/components/nws/coordinator.py` | R5 | leave it | as in `__init__.py` |
| microsoft/vscode+pairs | ac504ae607 | `src/vs/platform/agentHost/node/copilot/sessionCustomizationDiscovery.ts` | R5 | leave it | two designs for the same file watcher |
| microsoft/vscode+pairs | 8417feef29 | `src/vs/workbench/contrib/terminalContrib/suggest/common/terminalSuggestConfiguration.ts` | R5 | leave it | ours adds an index signature, theirs replaces the named keys with one |
| supabase/supabase+pairs | 62d34afef8 | `apps/studio/hooks/misc/useTableEditorFiltersSort.ts` | R5 | leave it | two rewrites of one `router.push` |

<a id="files-r1"></a>
### R1: Two different version numbers for one thing

2 files. Verdict: leave it.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| home-assistant/core+pairs | 65e454b1bd | `homeassistant/components/govee_light_local/manifest.json` | R1 | leave it | 3.1.0 and 3.3.1 |
| home-assistant/core+pairs | efed599ea6 | `homeassistant/components/matter/manifest.json` | R1 | leave it | 1.5.0 and 1.5.4 |

<a id="files-r6"></a>
### R6: One side deleted code that the other side changed

2 files. Verdict: leave it.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| home-assistant/core+pairs | a732a2a037 | `tests/components/nuheat/test_config_flow.py` | R6 | leave it | theirs replaces the test file with others, ours edits two mocks in it |
| supabase/supabase+pairs | 9ccb77b304 | `apps/studio/data/reports/database-charts.ts` | R6 | leave it | ours deletes two chart series, theirs recolours them |

<a id="files-r2"></a>
### R2: The same number used for two different things

1 file. Verdict: leave it.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| home-assistant/core+pairs | b8ebaca270 | `packages/pylint-home-assistant/README.md` | R2 | leave it | two lint rules both called `R7407` |

<a id="files-r7"></a>
### R7: Both sides added the same thing in two ways

1 file. Verdict: leave it.

| Repo | Merge | File | Kind | Verdict | Note |
|---|---|---|---|---|---|
| microsoft/vscode+pairs | 06b5d895c1 | `src/vs/workbench/contrib/terminalContrib/voice/browser/terminalVoice.ts` | R7 | leave it | two versions of one clickable microphone icon |
