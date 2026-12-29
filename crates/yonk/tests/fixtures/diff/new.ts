export function keep(a: number): number {
  return a + 1;
}

export function body(a: number): number {
  return a * 3;
}

export function newName(items: string[]): string {
  const out = items.map((s) => s.trim()).filter(Boolean);
  return out.join(",");
}

export function sig(a: number, b: number): number {
  return a - 1;
}

export function fresh(): string {
  return "hi";
}
