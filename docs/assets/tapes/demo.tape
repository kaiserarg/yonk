# `yonk demo`: 8 agent branches merged with plain git, then with Yonk.
# Render from the repository root with `bash docs/assets/render.sh demo`.
Output docs/assets/demo.gif

Require yonk

Set Shell bash
Set FontSize 16
Set Width 1400
Set Height 600
Set LineHeight 1.0
Set Padding 16
Set Framerate 12
Set TypingSpeed 60ms
# The site's colors (site/README.md, "The brand").
Set Theme { "name": "Yonk", "black": "#0f1112", "red": "#ff7a3d", "green": "#a9dfb4", "yellow": "#ffb491", "blue": "#a9c4ff", "magenta": "#cdb9ff", "cyan": "#a9c4ff", "white": "#f4f5f5", "brightBlack": "#a5abb0", "brightRed": "#ff7a3d", "brightGreen": "#a9dfb4", "brightYellow": "#ffb491", "brightBlue": "#a9c4ff", "brightMagenta": "#cdb9ff", "brightCyan": "#a9c4ff", "brightWhite": "#ffffff", "background": "#0f1112", "foreground": "#f4f5f5", "selection": "#2b2f32", "cursor": "#f4f5f5" }

Hide
Type "export PS1='$ ' && clear"
Enter
Show

Sleep 500ms
Type "yonk demo --speed 2"
Sleep 400ms
Enter
Sleep 12s
