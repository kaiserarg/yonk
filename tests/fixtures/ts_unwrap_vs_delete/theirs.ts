import { log } from "./log";

export function a(): number {
  return 1;
}

export function trace(msg: string): void {
  const line = `[trace] ${msg}`;
  log(line, 2);
}
