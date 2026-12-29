export class Queue<T> {
  private items: T[] = [];

  push(x: T): void {
    this.items.push(x);
  }
}
