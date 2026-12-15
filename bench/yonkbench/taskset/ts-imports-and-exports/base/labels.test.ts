import { test } from "node:test";
import assert from "node:assert/strict";
import { joinLabel } from "./labels.ts";

test("joinLabel", () => {
  assert.ok(joinLabel(["a", "b"]).startsWith("a"));
});
