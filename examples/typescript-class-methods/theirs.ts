export class Cart {
  private items: number[] = [];

  add(price: number): void {
    this.items.push(price);
  }

  clear(): void {
    this.items = [];
  }
}
