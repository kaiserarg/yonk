export function total(items: number[]): number {
  let sum = 0;
  for (const x of items) {
    sum += x;
  }
  const count = items.length;
  console.debug("items", count);
  return sum;
}
