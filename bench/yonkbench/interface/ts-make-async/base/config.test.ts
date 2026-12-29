import { test } from "node:test";
import assert from "node:assert/strict";
import { loadConfig } from "./config.ts";

test("default port", () => {
  assert.equal(loadConfig().port, 8080);
});
