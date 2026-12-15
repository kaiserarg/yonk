export function parse(input: string): number;
export function parse(input: string[]): number[];
export function parse(input: string | string[]): number | number[] {
  if (Array.isArray(input)) {
    return input.map((s) => Number(s));
  }
  return Number(input);
}
export function format(value: number): string;
export function format(value: number[]): string[];
export function format(value: number | number[]): string | string[] {
  if (Array.isArray(value)) {
    return value.map((v) => String(v));
  }
  return String(value);
}
