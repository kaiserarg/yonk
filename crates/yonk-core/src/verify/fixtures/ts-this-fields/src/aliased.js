import { DateTime as DT } from './barrel.js';

export class AliasedInterval {
  constructor(ms) {
    this.s = new DT(ms);
  }

  format() {
    return this.s.toISO();
  }
}
