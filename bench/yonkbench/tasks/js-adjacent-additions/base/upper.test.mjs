import { test } from "node:test";
import assert from "node:assert/strict";
import { upper } from "./strings.mjs";

test("upper", () => {
  assert.equal(upper("a"), "A");
});
