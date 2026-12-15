import { readFile } from "fs";

function helperB(): number {
  return 2;
}

// ---- fixtures

export function load(p: string) {
  return readFile(p);
}
