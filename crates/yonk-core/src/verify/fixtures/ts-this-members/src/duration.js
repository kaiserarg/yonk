export class Duration {
  constructor(ms) {
    this.ms = ms;
  }

  static fromMillis(ms) {
    return new Duration(ms);
  }

  toISO() {
    return 'PT' + this.ms;
  }

  toHuman() {
    return this.ms + 'ms';
  }
}
