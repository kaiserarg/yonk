export class DateTime {
  constructor(ms) {
    this.ms = ms;
  }

  static fromMillis(ms) {
    return new DateTime(ms);
  }

  toISO() {
    return 'T' + this.ms;
  }
}
