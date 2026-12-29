export class WholeTarget {
  toISO() {
    return 'W';
  }
}

Object.assign(WholeTarget.prototype, {});

export class WholeWrapper {
  constructor() {
    this.s = new WholeTarget();
  }

  format() {
    return this.s.toISO();
  }
}
