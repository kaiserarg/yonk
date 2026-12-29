import { test } from "node:test";
import assert from "node:assert/strict";
import { Stack } from "./stack.ts";

test("push then pop", () => {
  const s = new Stack<number>();
  s.push(1);
  assert.equal(s.pop(), 1);
});
