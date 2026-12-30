# yonk-cli

The `yonk` command, packaged for npm. Yonk is an agent-native semantic merge
engine: it merges code function by function, so parallel AI coding agents stop
hitting false merge conflicts.

```bash
npm i -g yonk-cli       # then run `yonk`
npx yonk-cli demo       # or try it without installing
```

Prebuilt binaries: Linux (x64, arm64), macOS (x64, arm64), Windows (x64,
arm64). npm
installs only the one for your machine, from an optional `@yonk/<os>-<arch>`
package. Elsewhere, use `cargo install yonk`, or point `YONK_BINARY` at a binary.

Shell completions for bash, zsh, fish and PowerShell ship in the package's
`completions/` directory, for example
`source "$(npm root -g)/yonk-cli/completions/yonk.bash"` in `~/.bashrc`.
`yonk completions <shell>` prints the same scripts.

Source and docs: https://github.com/kaiserarg/yonk
