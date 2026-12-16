export class Wide extends Error {
  toISO() {
    return 'W' + this.message;
  }
}
