import { DateTime } from './datetime.js';

export class BaseWrapper {
  constructor(ms) {
    this.s = new DateTime(ms);
  }

  format() {
    return this.s.toISO();
  }
}
