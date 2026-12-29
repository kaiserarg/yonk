export enum Color {
  Red = "red",
  Green = "green",
  Yellow = "yellow",
}

export function isWarm(c: Color): boolean {
  return c === Color.Red;
}
