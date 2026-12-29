export function total(items) {
  let sum = 0; // running total
  for (const x of items) {
    sum += x;
  }
  const count = items.length;
  console.log("items", count);
  return sum;
}
