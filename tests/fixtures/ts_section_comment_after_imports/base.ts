import { readFile } from "fs";

// ---- fixtures

export function load(p: string) {
  return readFile(p);
}
