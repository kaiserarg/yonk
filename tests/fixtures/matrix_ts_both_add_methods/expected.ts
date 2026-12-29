export class Counter {
  private n = 0;

  increment(): void {
    this.n += 1;
  }

  decrement(): void {
    this.n -= 1;
  }

  reset(): void {
    this.n = 0;
  }

  get(): number {
    return this.n;
  }
}
