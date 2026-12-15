# npm packaging

`yonk` ships on npm as `yonk-cli`, using the platform-package pattern of
esbuild and Biome:

- `yonk-cli/` is the main package. Its `bin/yonk.js` shim finds the native
  binary in whichever `@yonk-cli/<os>-<arch>` optional dependency npm installed
  and runs it with the same arguments and exit code. `YONK_BINARY` overrides
  the lookup.
- `scripts/stage.mjs` writes those platform packages from built binaries:

  ```bash
  node npm/scripts/stage.mjs --out npm/dist \
    x86_64-unknown-linux-musl=target/x86_64-unknown-linux-musl/release/yonk \
    aarch64-apple-darwin=target/aarch64-apple-darwin/release/yonk
  ```

  It writes `npm/dist/<os>-<arch>/` per binary and `npm/dist/yonk-cli/`, all at
  the workspace `Cargo.toml` version unless `--version` says otherwise. The
  release workflow publishes the platform packages first, then `yonk-cli`.

Tests: `node --test npm/test/*.test.mjs` (Node 18+).

## yonk-node (the napi addon)

`yonk-node/` packages the Node bindings (`crates/yonk-node`) the same way, as
the napi-rs per-platform layout: `yonk-node` is the main package, and its
`loader.js` picks the `@yonk-cli/node-<platform>` optional dependency that
matches the machine (`darwin-arm64`, `darwin-x64`, `linux-{x64,arm64}-{gnu,musl}`,
`win32-x64-msvc`; each platform package has `os`, `cpu` and, on Linux, `libc`
fields). With no match it throws an `Error` with code `YONK_NODE_NO_ADDON`
that says what it tried; `YONK_NODE_ADDON` points it at an addon of your own.

- `scripts/build-node.mjs [--release] [--target TRIPLE]` builds the addon with
  cargo and copies it to `yonk-node/yonk.<platform>.node`, where the loader
  finds it first (gitignored). `--dry-run` prints the plan.
- `scripts/stage-node.mjs` writes the packages from built addons:

  ```bash
  node npm/scripts/stage-node.mjs --out npm/dist \
    x86_64-unknown-linux-gnu=target/x86_64-unknown-linux-gnu/release/libyonk_node.so \
    aarch64-apple-darwin=target/aarch64-apple-darwin/release/libyonk_node.dylib
  ```

  It writes `npm/dist/node-<platform>/` per addon and `npm/dist/yonk-node/`.
  The release workflow's `node-build` and `node-npm` jobs build every
  platform's addon and publish these packages on each `v*` tag
  (docs/RELEASING.md, section 4).

Tests: `npm/test/yonk-node.test.mjs` (in the same `node --test` run). It loads
a real addon only when one is built (`cargo build -p yonk-node --features napi`
or `YONK_NODE_ADDON`) and skips that one test otherwise.
