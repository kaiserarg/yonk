// No `.test.` marker: the config's `include` makes this a test.
import { expect, test } from "vitest";
import { add } from "../src/add";
import { pairs } from "./fixtures/pairs";

test("add", () => {
  for (const [a, b, sum] of pairs) expect(add(a, b)).toBe(sum);
});
