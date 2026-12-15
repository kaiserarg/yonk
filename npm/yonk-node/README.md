# yonk-node

Yonk's entity-level semantic merge, in-process from Node.js. Yonk merges code
function by function, so parallel AI coding agents stop hitting false merge
conflicts. This package wraps `yonk-core` with [napi-rs](https://napi.rs), so
JS harnesses and Git hosts can merge without spawning the `yonk` binary.

```bash
npm i yonk-node
```

```js
const yonk = require("yonk-node");

const { text, conflicts, clean, report } = yonk.merge({
  base, ours, theirs,
  path: "src/math.ts",      // picks the language, like git's %P
  conflictStyle: "merge",   // optional: merge (default), diff3 or zdiff3
  markerSize: 7,            // optional
});
// report.strategy: "trivial", "entity", "git-identical" or "line:<reason>"

const entities = yonk.parseEntities(source, "src/math.ts");
```

Types ship in `index.d.ts`. Errors are thrown as `Error` objects with a stable
`code` (`YONK_INVALID_CONFLICT_STYLE`, `YONK_UNSUPPORTED_LANGUAGE`, ...).

## Prebuilt addons

npm installs only the addon for your machine, from an optional
`@yonk-cli/node-<platform>` package: `darwin-arm64`, `darwin-x64`,
`linux-x64-gnu`, `linux-arm64-gnu`, `linux-x64-musl`, `linux-arm64-musl`,
`win32-x64-msvc`. Elsewhere, or if optional dependencies were skipped,
`require("yonk-node")` throws an `Error` with code `YONK_NODE_NO_ADDON` that
says what it tried. To use an addon of your own, build it from a Yonk checkout:

```bash
node npm/scripts/build-node.mjs --release   # prints the .node path
```

and either keep it where the script puts it (next to `index.js`) or set
`YONK_NODE_ADDON` to its path.

Source and docs: https://github.com/kaiserarg/yonk
