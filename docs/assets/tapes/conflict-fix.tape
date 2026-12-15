# A real conflict with Yonk: preview it, merge, fix the one entity both agents
# rewrote, then check the result. Render with
# `bash docs/assets/render.sh conflict-fix`.
Output docs/assets/conflict-fix.gif

Require yonk
Require git

Set Shell bash
Set FontSize 16
Set Width 1400
Set Height 640
Set Padding 16
Set Framerate 12
Set TypingSpeed 40ms
Set Theme "Catppuccin Mocha"

Hide
Type "source docs/assets/tapes/setup-conflict.sh && export PS1='agent-a$ ' && clear"
Enter
Sleep 3s
Show

Type "# Both agents rewrote applyCoupon() and each added a new function."
Enter
Type "yonk preview agent-b"
Enter
Sleep 2500ms
Type "git merge agent-b"
Enter
Sleep 2s
Type "clear"
Enter
Type "# One conflict, scoped to applyCoupon(); removeItem() and clearCart() merged."
Enter
Type "cat src/cart.ts && rm src/cart.ts.orig"
Enter
Sleep 5s
Type "clear"
Enter
Type "# Keep our 15% coupon: drop the markers and their version of the line."
Enter
Type "sed -i.orig '/^<<<<<<< /d; /^=======$/,/^>>>>>>> /d' src/cart.ts && rm src/cart.ts.orig"
Enter
Type "grep -n SAVE10 src/cart.ts"
Enter
Sleep 1500ms
Type "git commit -qam 'Merge agent-b' && yonk check"
Enter
Sleep 5s
