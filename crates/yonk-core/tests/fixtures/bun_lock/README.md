# `bun.lock` fixtures

Real lockfiles, unchanged:

| File | Source | License of the project |
|---|---|---|
| `oven-sh-bun.bun.lock` | [oven-sh/bun `bun.lock`](https://github.com/oven-sh/bun/blob/eb0b80c9f7029945e9587a05bdaf62cca6cfbf98/bun.lock) | MIT |
| `elysia.bun.lock` | [elysiajs/elysia `bun.lock`](https://github.com/elysiajs/elysia/blob/80f63b9ec0d32f5ba85b2ec15c840347073e2dcd/bun.lock) | MIT |

`generated-*.bun.lock` were written by Bun 1.4.5 for a workspace with the
packages `app` and `lib`: `base`, then `ours` adds `chalk` to `app`, `theirs`
adds `strip-ansi` to `lib`, and `both` is what Bun writes with the two changes.
