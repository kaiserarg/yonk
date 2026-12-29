<!-- yonk: begin (from integrations/gemini-cli/GEMINI.snippet.md) -->
## Parallel agents: Yonk

[Yonk](https://github.com/kaiserarg/yonk) merges this repository function by
function, so agents editing different functions of one file do not conflict,
and it flags what a clean merge can still break. Git hooks check each merge.
No pre-edit hook covers Gemini CLI yet, so before you edit a function run
`yonk radar <path>::<name>` to see whether another agent is changing it.

**At the start of a session**, run `yonk orient` to see where things stand,
unless a session-start hook already put that brief in your context.

Reach for these:

- `yonk conflicts`, then `yonk resolve`: after a merge stops on conflicts.
- `yonk show <path>::<name>`: one function's source.
- `yonk edit replace <path>::<name>`: write code by function.
- `yonk run -- <test command>`: run tests, print only the failures.

For everything else: `yonk capabilities --json`.
<!-- yonk: end -->
