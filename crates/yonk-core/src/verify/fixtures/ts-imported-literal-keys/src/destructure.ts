import { normalizeUnit } from './util.js';

export function destructure(duration: any, unit: string): any {
  const { [normalizeUnit(unit)]: value } = duration;
  return value;
}
