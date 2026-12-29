import { expect, test } from "vitest";
import { banner } from "./banner";

test("banner", () => {
  expect(banner("hi")).toBe("** HI **");
});
