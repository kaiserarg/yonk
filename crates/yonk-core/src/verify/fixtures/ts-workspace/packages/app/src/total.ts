import { add } from "@acme/shared";

export function total(xs: number[]): number {
  return xs.reduce((a, b) => add(a, b), 0);
}
