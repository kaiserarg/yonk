import { readFile } from "fs";

function helperA(): number {
  return 1;
}

function helperB(): number {
  return 2;
}

// ---- fixtures

export function load(p: string) {
  return readFile(p);
}
