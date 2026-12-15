export function keep(a: number): number {
  return a + 1;
}

export function body(a: number): number {
  return a * 2;
}

export function gone(): void {
  console.log("bye");
}

export function oldName(items: string[]): string {
  const out = items.map((s) => s.trim()).filter(Boolean);
  return out.join(",");
}

export function sig(a: number): number {
  return a - 1;
}
