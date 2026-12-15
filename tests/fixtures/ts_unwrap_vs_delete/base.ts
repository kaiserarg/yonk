import { log } from "./log";

export function a(): number {
  return 1;
}

if (process.env.DEBUG) {
  function trace(msg: string): void {
    const line = `[trace] ${msg}`;
    log(line);
  }
}
