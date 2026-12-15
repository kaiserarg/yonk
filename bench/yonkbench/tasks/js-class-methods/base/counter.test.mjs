import { test } from "node:test";
import assert from "node:assert/strict";
import { Counter } from "./counter.mjs";

test("Counter", () => {
  assert.equal(new Counter().inc().n, 1);
});
