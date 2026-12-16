import { DateTime } from './datetime.js';

export class Interval {
  constructor(ms) {
    this.s = new DateTime(ms);
  }

  format() {
    return this.s.toISO();
  }

  toISO() {
    return this.s.toISO();
  }

  summary() {
    return '[' + this.toISO() + ']';
  }
}
