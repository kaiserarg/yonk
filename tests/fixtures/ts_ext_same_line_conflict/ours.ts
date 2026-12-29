export enum Level {
  Low = 1,
  High = 2,
}

export const threshold = (l: Level): number => (l === Level.High ? 20 : 1);
