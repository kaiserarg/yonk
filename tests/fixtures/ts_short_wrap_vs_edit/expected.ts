import { a } from "./a";

if (process.env.DEBUG) {
  function f(x: number): number {
    return a(x) + 2;
  }
}

export function g(): number {
  return 2;
}
