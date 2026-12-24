import { add } from "@/lib/add";

export function total(xs: number[]): number {
  return xs.reduce((a, b) => add(a, b), 0);
}
