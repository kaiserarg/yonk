import { dep0 } from "./m0";
import { dep1 } from "./m1";

export function f1(a: number): number {
  const b = dep1(a, 0);
  const c = b + 1;
  return c;
}

if (process.env.DEBUG) {
  function f0(a: number): number {
    const b = dep0(a, 0);
    const c = b + 0;
    return c * 2;
  }
}
