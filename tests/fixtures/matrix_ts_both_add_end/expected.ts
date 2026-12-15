export function add(a: number, b: number): number {
  return a + b;
}

export function scale(value: number, factor: number): number {
  const result = value * factor;
  return result;
}

export function negate(a: number): number {
  return -a;
}

export function square(a: number): number {
  return a * a;
}

export function cube(a: number): number {
  return a * a * a;
}
