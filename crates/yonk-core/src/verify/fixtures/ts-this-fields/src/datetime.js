export class DateTime {
  constructor(ms) {
    this.ms = ms;
  }

  toISO() {
    return 'T' + this.ms;
  }
}
