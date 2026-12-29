import { sep } from "node:path";

export function joinLabel(parts: string[]): string {
  return parts.join(sep);
}
