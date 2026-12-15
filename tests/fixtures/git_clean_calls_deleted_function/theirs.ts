export function formatDate(d: Date): string {
  return d.toISOString().slice(0, 10);
}

export function header(d: Date): string {
  return `Report ${formatDate(d)}`;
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
