export enum Color {
  Black = "black",
  Red = "red",
  Green = "green",
  Yellow = "yellow",
  Orange = "orange",
}

export function isWarm(c: Color): boolean {
  return c === Color.Red || c === Color.Orange;
}
