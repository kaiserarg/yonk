export class Duration {
  values: Record<string, number>;

  constructor(values: Record<string, number>) {
    this.values = values;
  }

  static fromObject(values: Record<string, number>) {
    return new Duration(values);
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
}
