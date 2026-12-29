import { mul } from './math';

export const fmt = (n: number): string => `${mul(n, 1)}`;

export function shout(s: string): string {
  return s.toUpperCase();
}
