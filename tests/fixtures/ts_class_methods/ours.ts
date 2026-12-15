export class Counter {
  count = 0;

  inc(): void {
    this.count += 1;
  }

  dec(): void {
    this.count -= 1;
  }
}
