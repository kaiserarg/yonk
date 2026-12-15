// App entry.
import { readFile } from "node:fs/promises";
import path from "node:path";

export async function load(p: string): Promise<string> {
  return readFile(path.resolve(p), "utf8");
}
