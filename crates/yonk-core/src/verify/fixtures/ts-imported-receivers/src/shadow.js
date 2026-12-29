import { DateTime } from './datetime.js';

export function shadowed(ms, DateTime) {
  const d = new DateTime(ms);
  return d.toISO();
}
