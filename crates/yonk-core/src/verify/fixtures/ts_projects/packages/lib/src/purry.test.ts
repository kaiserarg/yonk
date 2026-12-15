import { purry } from "./purry";

test("purry", () => expect(purry((x) => x, 1)).toBe(1));
