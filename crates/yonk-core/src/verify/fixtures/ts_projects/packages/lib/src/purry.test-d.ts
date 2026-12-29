import { purry } from "./purry";

test("purry types", () => expectTypeOf(purry).returns.toEqualTypeOf<number>());
