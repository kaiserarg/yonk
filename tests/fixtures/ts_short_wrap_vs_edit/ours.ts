import { a } from "./a";

if (process.env.DEBUG) {
  function f(x: number): number {
    return a(x) + 1;
  }
}

export function g(): number {
  return 2;
}
