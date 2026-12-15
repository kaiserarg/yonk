import { test } from "node:test";
import assert from "node:assert/strict";
import { maxItems } from "./limits.mjs";

test("maxItems", () => {
  assert.ok(maxItems() > 0);
});
