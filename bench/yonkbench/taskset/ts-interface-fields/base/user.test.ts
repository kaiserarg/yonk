import { test } from "node:test";
import assert from "node:assert/strict";
import { display } from "./user.ts";

test("display", () => {
  assert.equal(display({ id: 1, name: "Ada" }), "Ada (#1)");
});
