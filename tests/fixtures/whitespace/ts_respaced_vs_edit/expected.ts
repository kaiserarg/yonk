export function total(items: number[]): number {
  let sum = 0;
  for (const item of items) {
    sum += item * 2;
  }
  return sum;
}
