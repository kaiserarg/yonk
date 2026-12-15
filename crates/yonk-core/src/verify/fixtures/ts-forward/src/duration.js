export class Duration {
  constructor(ms) {
    this.ms = ms;
  }

  toHours() {
    return this.ms / 3600000;
  }

  toDays() {
    return this.ms / 86400000;
  }
}
