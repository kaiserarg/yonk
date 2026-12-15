import { test } from "node:test";
import assert from "node:assert/strict";
import { pageUrl } from "./page.ts";

test("pageUrl", () => {
  assert.equal(pageUrl("Hello World"), "/p/hello-world");
});
