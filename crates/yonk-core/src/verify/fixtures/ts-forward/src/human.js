import { call } from './lookup.js';

// Builds the name `call` looks up: `toHours`, `toDays`.
export function inUnit(d, unit) {
  return call(d, 'to' + unit);
}
