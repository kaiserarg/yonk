# A Claude Code session where Yonk's radar hook stops an edit. The hook is the
# one `yonk init --agent` installs (.claude/hooks/yonk-radar.py); the tape feeds
# it the PreToolUse payload Claude Code sends before an Edit, so no live Claude
# session is needed. Render with `bash docs/assets/render.sh radar-hook`.
Output docs/assets/radar-hook.gif

Require yonk
Require python3
Require git

Set Shell bash
Set FontSize 16
Set Width 1400
Set Height 520
Set Padding 16
Set Framerate 12
Set TypingSpeed 40ms
Set Theme "Catppuccin Mocha"

Hide
Type "source docs/assets/tapes/setup-radar.sh && export CLAUDE_PROJECT_DIR=$PWD PS1='agent-b$ ' && clear"
Enter
Sleep 3s
Show

Type "# agent-a is rewriting total() in src/cart.ts (uncommitted, its own worktree)."
Enter
Type "# agent-b, a Claude Code session, has Yonk's pre-edit hook:"
Enter
Type "cat .claude/settings.json"
Enter
Sleep 3s
Type "clear"
Enter
Type "# Claude asks to Edit src/cart.ts; the hook gets this payload first:"
Enter
Type "python3 -m json.tool ../edit.json"
Enter
Sleep 3s
Type "clear"
Enter
Type `python3 "$CLAUDE_PROJECT_DIR/.claude/hooks/yonk-radar.py" < ../edit.json; echo "exit $?"`
Sleep 300ms
Enter
Sleep 2s
Type "# Exit 2: Claude Code blocks the Edit and shows agent-b the message above."
Enter
Sleep 6s
