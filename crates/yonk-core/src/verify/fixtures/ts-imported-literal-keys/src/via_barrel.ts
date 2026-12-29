import { normalizeUnit } from './barrel.js';

export function viaBarrel(duration: any, unit: string): any {
  return duration[normalizeUnit(unit)];
}
