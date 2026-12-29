export class Queue {
  drain(): void {
    this.items.length = 0;
  }
}
