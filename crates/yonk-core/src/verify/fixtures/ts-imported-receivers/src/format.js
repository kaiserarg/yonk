import { DateTime } from './datetime.js';
import { DateTime as DT } from './luxon.js';
import { Wide } from './wide.js';

export function direct(ms) {
  const d = new DateTime(ms);
  return d.toISO();
}

export function aliased(ms) {
  const d = new DT(ms);
  return d.toISO();
}

export function viaFactory(ms) {
  const d = DateTime.fromMillis(ms);
  return d.toISO();
}

export function wide(ms) {
  const d = new Wide(ms);
  return d.toISO();
}
