export enum Color {
  Black = "black",
  Red = "red",
  Green = "green",
  Yellow = "yellow",
}

export function isWarm(c: Color): boolean {
  return c === Color.Red;
}
