import { expect, test } from "vitest";
import { shout } from "./shout";

test("shout", () => {
  expect(shout("a")).toBe("A");
});
