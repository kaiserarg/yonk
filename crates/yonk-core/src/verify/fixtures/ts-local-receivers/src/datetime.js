export class DateTime {
  constructor(ms) {
    this.ms = ms;
  }

  static fromMillis(ms) {
    return new DateTime(ms);
  }

  // May return a plain object: not a factory.
  static parse(s) {
    if (!s) {
      return { toISO: () => '' };
    }
    return new DateTime(Number(s));
  }

  // Luxon's shape: a local instance, then `inst.toISO()`.
  static fromObject(obj) {
    const inst = new DateTime(obj.ms);
    return inst.toISO();
  }

  static fromFactory(ms) {
    const inst = DateTime.fromMillis(ms);
    return inst.toISO();
  }

  static fromParsed(s) {
    const inst = DateTime.parse(s);
    return inst.toISO();
  }

  toISO() {
    return 'T' + this.ms;
  }
}
