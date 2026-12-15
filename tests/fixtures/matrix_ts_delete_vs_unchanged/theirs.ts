export function add(a: number, b: number): number {
  return (a + b) | 0;
}

export function scale(value: number, factor: number): number {
  const result = value * factor;
  return result;
}

export function negate(a: number): number {
  return -a;
}
