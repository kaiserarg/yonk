import { Duration } from './duration.js';
import { fmt } from './util.js';

export class DateTime {
  constructor(ms) {
    this.ms = ms;
  }

  static fromMillis(ms) {
    return new DateTime(ms);
  }

  diff(other) {
    return Duration.fromMillis(this.ms - other.ms);
  }

  toISO() {
    return fmt(this.ms);
  }

  toString() {
    return this.toISO();
  }
}
