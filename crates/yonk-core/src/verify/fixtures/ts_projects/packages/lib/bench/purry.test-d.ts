// Outside the "types" project's `include`: Vitest never runs it.
import { purry } from "../src/purry";

test("bench purry types", () => expectTypeOf(purry).returns.toEqualTypeOf<number>());
