# Minimal libc for the playground's wasm32-unknown-unknown build

wasm32-unknown-unknown has no C library, and the tree-sitter runtime and the
grammars Yonk uses are C. tree-sitter 0.26 compiles `stdio.c`, `stdlib.c` and
`string.c` from the directory the `tree-sitter-language` crate advertises as
its `wasm-src` build metadata; `tree-sitter-language` 0.1.7 and later point
that at files that deliberately fail to compile (they target tree-sitter
0.27), and the 0.1.6 allocator writes to address 0 unless the wasm store
resets it first. So `site/playground/build.sh` overrides that metadata
(`--config target.wasm32-unknown-unknown.tree-sitter-language.wasm-src=...`)
to point at this directory, and compiles against the headers
`tree-sitter-language` ships.

- `stdlib.c`: `malloc`/`calloc`/`realloc`/`free` (power-of-two size classes
  with free lists, pages from `memory.grow`, so it coexists with Rust's own
  allocator), `abort`, and the `<wctype.h>`/`<ctype.h>` functions the grammar
  scanners call. Non-ASCII character classes are an approximation: letters are
  every code point that is not a known space or punctuation range.
- `string.c`: the `<string.h>` functions.
- `stdio.c`: `snprintf`/`vsnprintf` and no-op `FILE` functions (only used for
  tree-sitter's debug graphs, which Yonk never enables).

Remove this directory once yonk-core moves to tree-sitter 0.27, which ships
its own wasm libc.
