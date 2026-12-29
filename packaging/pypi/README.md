# yonk-cli

**Semantic merge for parallel AI coding agents.** Yonk is a Git merge driver
that merges code function by function instead of line by line, so parallel
agents stop hitting false merge conflicts, and it flags the semantic breaks Git
lets through.

This PyPI package ships the native `yonk` binary; there is no Python API.
The PyPI package named `yonk` is an unrelated project.

```sh
uvx yonk-cli --version  # run without installing
pipx install yonk-cli   # or: uv tool install yonk-cli; the command is `yonk`
yonk setup              # inside a git repository
```

Other ways to install (npm, Homebrew, the curl script, `cargo binstall`) and
the docs: <https://github.com/kaiserarg/yonk>.
