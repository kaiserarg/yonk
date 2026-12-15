export function add(a: number, b: number): number {
  return a + b;
}

export function mul(a: number, b: number): number {
  let r = 0;
  for (let i = 0; i < b; i++) r = add(r, a);
  return r;
}

export function unused(): number {
  return 0;
}

export class Calc {
  sum(xs: number[]): number {
    return xs.reduce((a, b) => add(a, b), 0);
  }
}
