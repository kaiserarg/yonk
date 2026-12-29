import { normalizeUnit as norm } from './util.js';

export function aliased(duration: any, unit: string): any {
  return duration[norm(unit)];
}
