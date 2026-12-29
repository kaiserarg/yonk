export class ConfigInterval {
  constructor(config) {
    this.s = config.start;
  }

  format() {
    return this.s.toISO();
  }
}
