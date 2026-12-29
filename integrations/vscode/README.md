# Yonk for VS Code and Cursor

See, in the editor, which coding agent or branch holds or changed each
function of the file you are reading. The extension runs the
[Yonk](https://github.com/kaiserarg/yonk) CLI on file open and save:

- `yonk who --json`: live claims (`yonk claim <path>::<symbol>`). A blue dot
  in the gutter marks a claimed function; hover it to see the agent, the
  branch and when the claim expires.
- `yonk radar --json <file>`: functions that another local worktree or branch
  changed since your merge base, committed or not. A yellow warning sign marks
  them; hover it to see the branch, the worktree, the agent and the kind of
  change. Older yonk builds without `radar` are detected and skipped.

A whole-file claim or a file-level change (a language Yonk can't split into
functions) is shown on the first line. The extension finds functions with the
editor's own symbol provider and falls back to a text search for the
definition, so it works for any language with a language server, and for
TypeScript/JavaScript, Python and Go without one.

Local only: the extension starts the `yonk` binary and `git rev-parse`, and
never touches the network. It is disabled in untrusted workspaces.

## Requirements

Install Yonk (`npm i -g yonk-cli`, `cargo install yonk`, or the install
script) so that `yonk` is on your `PATH`, or set `yonk.path`. Run
`yonk setup` once in the repository to register the merge driver; the
extension itself only reads claims and radar.

## Settings

| Setting | Default | What it does |
| --- | --- | --- |
| `yonk.enabled` | `true` | Show claims and radar warnings. |
| `yonk.path` | `yonk` | Path to the yonk binary (machine setting; a workspace can't change it). |
| `yonk.radar` | `true` | Also run `yonk radar --json`. |
| `yonk.timeoutMs` | `10000` | Kill a yonk run that takes longer. |

Command: **Yonk: Refresh claims and radar** re-runs both for the visible
editors. Errors (yonk missing, not a git repository) go to the **Yonk**
output channel, never to a popup.

## Develop

```bash
cd integrations/vscode
npm ci
npm test            # compiles, then runs the unit tests (test/claims.test.ts)
npx vsce package    # builds yonk-vscode-<version>.vsix
```

`src/claims.ts` holds the logic (JSON parsing, which lines to decorate) and
has no `vscode` import, so the tests run in plain Node. `src/extension.ts` is
the editor glue. Cursor installs the same `.vsix` (and reads Open VSX).

CI runs `npm ci`, `npm test` and `vsce package` on every change under
`integrations/vscode/` (`.github/workflows/vscode.yml`).
