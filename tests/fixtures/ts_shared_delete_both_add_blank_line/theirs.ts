export class Queue {
  shift(): string | undefined {
    return this.items.shift();
  }
}
