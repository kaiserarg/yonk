export function purry(fn: (x: number) => number, x: number): number {
  return fn(x);
}

export function twice(x: number): number {
  return x * 2;
}
