export function pick(xs: string[]): string;
export function pick(xs: number[]): number;
export function pick(xs: boolean[]): boolean;
export function pick(xs: unknown[]): unknown {
  return xs[xs.length - 1];
}
