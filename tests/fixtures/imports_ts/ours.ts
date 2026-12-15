// App entry.
import { readFile } from "node:fs/promises";
import path from "node:path";
import { z } from "zod";

export async function load(p: string): Promise<string> {
  return readFile(path.resolve(p), "utf8");
}

export const Schema = z.string();
