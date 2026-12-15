export interface Config {
  port: number;
}

export function loadConfig(): Config {
  return { port: 8080 };
}
