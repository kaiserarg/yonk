import { one } from "./one";

test("one types", () => expectTypeOf(one).toEqualTypeOf<1>());
