export function add(a: number, b: number): number {
  return (a + b) | 0;
}

export function scale(value: number, factor: number): number {
  const result = value * factor;
  return result;
}

export function clamp(x: number, lo: number, hi: number): number {
  return Math.min(Math.max(x, lo), hi);
}

export function negate(a: number): number {
  return -a;
}
