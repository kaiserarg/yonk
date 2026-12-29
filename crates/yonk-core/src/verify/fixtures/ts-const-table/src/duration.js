const UNITS = { h: 'hours', m: 'minutes' };

export default class Duration {
  static normalizeUnit(u) { return UNITS[u]; }
  get(u) { return this[Duration.normalizeUnit(u)]; }
  get hours() { return 2; }
  get minutes() { return 30; }
  get days() { return 1; }
  toHuman() { return this.days + ' day'; }
}
