import { normalizeUnit } from './util.js';

export function direct(duration: any, unit: string): any {
  return duration[normalizeUnit(unit)];
}
