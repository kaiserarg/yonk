# `yonk demo`: 8 agent branches merged with plain git, then with Yonk.
# Render from the repository root with `bash docs/assets/render.sh demo`.
Output docs/assets/demo.gif

Require yonk

Set Shell bash
Set FontSize 16
Set Width 1400
Set Height 560
Set Padding 16
Set Framerate 12
Set TypingSpeed 60ms
Set Theme "Catppuccin Mocha"

Hide
Type "export PS1='$ ' && clear"
Enter
Show

Sleep 500ms
Type "yonk demo --speed 2"
Sleep 400ms
Enter
Sleep 7s
