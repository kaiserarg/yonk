import { twice } from "./purry";
import { gen } from "./gen.test-helpers";

test("twice is even", () => gen().forEach((x) => expect(twice(x) % 2).toBe(0)));
