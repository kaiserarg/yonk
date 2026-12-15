# yonk-node

Node.js bindings for `yonk-core`, built with [napi-rs](https://napi.rs), so JS
harnesses and Git hosts can run Yonk's entity-level merge in-process instead of
spawning the `yonk` binary. It is packaged for npm as `yonk-node` (see
`npm/yonk-node/` and `npm/README.md`; `require("yonk-node")` picks the prebuilt
addon for the machine). To build the addon from source:

```bash
node npm/scripts/build-node.mjs --release   # cargo build + copy next to npm/yonk-node/index.js
# or by hand:
cargo build -p yonk-node --features napi --release
cp target/release/libyonk_node.so yonk.node   # .dylib on macOS, yonk_node.dll on Windows
```

## API

```js
const yonk = require("./yonk.node");

const { text, conflicts, clean, report } = yonk.merge({
  base, ours, theirs,
  path: "src/math.ts",      // picks the language, like git's %P
  conflictStyle: "merge",   // optional: merge (default), diff3 or zdiff3
  markerSize: 7,            // optional: conflict-marker length (0 or unset: 7)
});
// report: { strategy, fallbackReason?, entities?, lineConflicts? }
// strategy is "trivial", "entity", "git-identical" or "line:<reason>",
// the same names `yonk stats` uses.

const entities = yonk.parseEntities(source, "src/math.ts");
// [{ kind: "function", name: "add", start, end, startLine, endLine }, ...]
```

Errors are thrown as `Error` objects with a stable `code`
(`YONK_INVALID_CONFLICT_STYLE`, `YONK_INVALID_MARKER_SIZE`,
`YONK_UNSUPPORTED_LANGUAGE`, `YONK_PARSE_ERROR`, `YONK_EMPTY_PATH`, ...);
arguments of the wrong type throw napi's `TypeError`-style conversion error.
The bindings never panic: a failure inside the entity merge falls back to the
line merge, exactly as the `yonk merge` driver does.

## Example

Two agents add a function at the end of the same file. Git's line merge
conflicts; Yonk merges them function by function, and `merge()` returns the
same text as `yonk merge --conflict-style merge`.

```ts base
export function add(a: number, b: number): number {
  return a + b;
}
```

```ts ours
export function add(a: number, b: number): number {
  return a + b;
}

export function sub(a: number, b: number): number {
  return a - b;
}
```

```ts theirs
export function add(a: number, b: number): number {
  return a + b;
}

export function mul(a: number, b: number): number {
  return a * b;
}
```

```js
const out = yonk.merge({ base, ours, theirs, path: "src/math.ts" });
out.clean;            // true
out.report.strategy;  // "entity"
```

## Tests

```bash
cargo test -p yonk-node                        # Rust layer (part of scripts/verify.sh)
node --test crates/yonk-node/test/merge.test.mjs   # builds the addon and the CLI, then compares them
```
