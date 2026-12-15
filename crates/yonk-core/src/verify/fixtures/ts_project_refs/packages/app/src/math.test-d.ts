import type { Pair } from "./math";

expectTypeOf<Pair>().toEqualTypeOf<[number, number]>();
