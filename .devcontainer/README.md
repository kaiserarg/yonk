# Try Yonk in the browser

`devcontainer.json` here makes a GitHub Codespace (or a local Dev Container)
with `yonk` on the `PATH`. When the container is created it runs
[`install.sh`](../install.sh) to fetch the latest release binary; if that
fails (no release yet, or no network to GitHub releases), it builds `yonk`
from this checkout with `cargo install`, which takes a few minutes. Either
way the binary lands in `~/.local/bin`.

When the terminal attaches it prints how to start:

```sh
yonk demo
```

The demo is offline: it builds throwaway repositories in a temp directory and
merges eight scripted agent branches with plain git and with Yonk.

## Badge for the README and the site

```markdown
[![Open in GitHub Codespaces](https://github.com/codespaces/badge.svg)](https://codespaces.new/kaiserarg/yonk?quickstart=1)
```

`quickstart=1` reuses an existing codespace for the repository instead of
asking every time. The badge picks up this `devcontainer.json`, since it is
the repository's only dev container configuration.

## Local Dev Containers

In VS Code with the Dev Containers extension, run "Dev Containers: Reopen in
Container" from a clone of the repository. The same install and greeting run.
