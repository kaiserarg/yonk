import { expect, test } from "vitest";
import { shout } from "@/lib/shout";

test("shout", () => {
  expect(shout("a")).toBe("A");
});
