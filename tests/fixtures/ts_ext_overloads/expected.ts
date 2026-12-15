export function parse(input: string): number;
export function parse(input: string[]): number[];
export function parse(input: string | string[]): number | number[] {
  if (Array.isArray(input)) {
    return input.map((s) => Number(s.trim()));
  }
  return Number(input.trim());
}
export function format(value: number, digits?: number): string;
export function format(value: number[], digits?: number): string[];
export function format(value: number | number[], digits = 2): string | string[] {
  if (Array.isArray(value)) {
    return value.map((v) => v.toFixed(digits));
  }
  return value.toFixed(digits);
}
