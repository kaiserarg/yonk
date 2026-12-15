# Yonk for Codex

Codex reads `AGENTS.md` files from the repository root (and from
`~/.codex/AGENTS.md` for all your projects). `AGENTS.snippet.md` teaches Codex to
check `yonk who`, claim symbols with `yonk claim` before editing, and confirm the
merge driver is installed.

## Install

1. Install Yonk (`npm i -g yonk-cli`, `cargo install yonk`, or the install
   script) and run `yonk setup` in the repository.
2. Append the snippet to the repository's `AGENTS.md`:

   ```bash
   cat integrations/codex/AGENTS.snippet.md >> AGENTS.md
   ```

   Or append it to `~/.codex/AGENTS.md` to use it in every repository.

3. Optional, recommended: install the pre-edit hook, which runs `yonk radar`
   before every `apply_patch` and blocks an edit to a file another worktree
   or branch already changed. See "Codex" in `integrations/README.md`, or let
   `yonk init --agent` install it (`.codex/hooks.json` and
   `.codex/hooks/yonk-radar.py`), then trust it with `/hooks` in Codex.

The snippet sits between `yonk: begin` and `yonk: end` HTML comments; to
update it, replace that block with the new file.

Any other agent that reads `AGENTS.md` can use the same snippet.
