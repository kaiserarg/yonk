import { expect, test } from "@jest/globals";
import { shout } from "@/lib/shout";

test("shout", () => {
  expect(shout("a")).toBe("A");
});
