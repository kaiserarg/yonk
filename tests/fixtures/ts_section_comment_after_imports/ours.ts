import { readFile } from "fs";

function helperA(): number {
  return 1;
}

// ---- fixtures

export function load(p: string) {
  return readFile(p);
}
