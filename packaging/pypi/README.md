# yonk

**Semantic merge for parallel AI coding agents.** Yonk is a Git merge driver
that merges code function by function instead of line by line, so parallel
agents stop hitting false merge conflicts, and it flags the semantic breaks Git
lets through.

This PyPI package ships the native `yonk` binary; there is no Python API.

```sh
uvx yonk --version      # run without installing
pipx install yonk       # or: uv tool install yonk
yonk setup              # inside a git repository
```

Other ways to install (npm, Homebrew, the curl script, `cargo binstall`) and
the docs: <https://github.com/kaiserarg/yonk>.
