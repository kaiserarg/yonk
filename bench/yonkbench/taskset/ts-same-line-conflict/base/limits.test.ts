import { test } from "node:test";
import assert from "node:assert/strict";
import { allowed } from "./limits.ts";

test("small uploads are allowed", () => {
  assert.equal(allowed(1), true);
});
