// luxon's `Duration`: `get` and `pick` look a member up by a key that
// `normalizeUnit` or `unitKey` picks from string literals; `lookup` by one
// a key function may build at run time.
function unitKey(unit) {
  return { day: 'days', days: 'days' }[unit];
}

export default class Duration {
  constructor(values) {
    this.values = values;
  }

  static fromObject(values) {
    return new Duration(values);
  }

  static normalizeUnit(unit) {
    const normalized = {
      hour: 'hours',
      hours: 'hours',
      minute: 'minutes',
      minutes: 'minutes',
    }[unit ? unit.toLowerCase() : unit];

    if (!normalized) throw new Error(`Invalid unit ${unit}`);

    return normalized;
  }

  static loose(unit) {
    return unit === 'h' ? 'hours' : unit.toLowerCase();
  }

  get hours() {
    return this.values.hours || 0;
  }

  get minutes() {
    return this.values.minutes || 0;
  }

  get days() {
    return this.values.days || 0;
  }

  toHuman() {
    return `${this.days}d`;
  }

  get(unit) {
    return this[Duration.normalizeUnit(unit)];
  }

  pick(unit) {
    return this[unitKey(unit)];
  }

  lookup(unit) {
    return this[Duration.loose(unit)];
  }
}
