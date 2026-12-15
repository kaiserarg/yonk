export function header(d: Date): string {
  return `Report ${d.toLocaleDateString()}`;
}

export function total(xs: number[]): number {
  return xs.reduce((a, b) => a + b, 0);
}

export function average(xs: number[]): number {
  return total(xs) / xs.length;
}

export function footer(d: Date): string {
  return `Generated ${formatDate(d)}`;
}
