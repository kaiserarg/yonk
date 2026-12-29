export function add(a: number, b: number): number {
  return a + b;
}

export function area(w: number, h: number = w): number {
  const a = Math.abs(w * h);
  return a;
}

export function negate(a: number): number {
  return -a;
}
