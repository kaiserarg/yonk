export class Counter {
  count = 0;

  inc() {
    this.count += 1;
  }

  dec() {
    this.count -= 1;
  }

  reset() {
    this.count = 0;
  }
}
