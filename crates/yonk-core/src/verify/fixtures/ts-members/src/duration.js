import { DateTime } from './datetime.js';
import { pad, span } from './util.js';

export class Duration {
  constructor(ms) {
    this.ms = ms;
  }

  static fromMillis(ms) {
    return new Duration(ms);
  }

  get hours() {
    return this.ms / 3600000;
  }

  toHuman() {
    return pad(this.hours) + 'h';
  }

  plusTo(dt) {
    return DateTime.fromMillis(dt.ms + this.ms);
  }

  // Looks its own members up by a name built at run time: may call any.
  get(unit) {
    return this[unit.toLowerCase()];
  }

  span() {
    return span(this.ms);
  }
}
