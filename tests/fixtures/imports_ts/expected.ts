// App entry.
import { readFile } from "node:fs/promises";
import path from "node:path";
import { z } from "zod";
import chalk from "chalk";

export async function load(p: string): Promise<string> {
  return readFile(path.resolve(p), "utf8");
}

export const Schema = z.string();

export function warn(msg: string): void {
  console.log(chalk.yellow(msg));
}
