// App entry.
import { readFile } from "node:fs/promises";
import path from "node:path";
import chalk from "chalk";

export async function load(p: string): Promise<string> {
  return readFile(path.resolve(p), "utf8");
}

export function warn(msg: string): void {
  console.log(chalk.yellow(msg));
}
