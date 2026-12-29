import { Duration } from './duration.js';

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
    return 'T' + this.ms;
  }

  // A protocol name, so part of the class: calls only its own `toISO`.
  toJSON() {
    return this.toISO();
  }
}
