import { normalizeUnit } from './util.js';

export function mixed(duration: any, unit: string, key: string): any {
  const proven = duration[normalizeUnit(unit)];
  // One failed/dynamic lookup keeps the whole symbol wide, even though the
  // other lookup resolves through normalizeUnit.
  return proven + duration[key.toLowerCase()];
}
