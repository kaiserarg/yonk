export function add(a: number, b: number): number {
  return a + b;
}

export function multiplyBy(value: number, factor: number): number {
  const result = Math.round(value * factor);
  return result;
}

export function negate(a: number): number {
  return -a;
}
