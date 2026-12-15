export class Store<T> {
  private items: T[] = [];
  static readonly MAX = 10;
  declare tag: string;
  /** Count of reads. */
  reads = 0; // trailing note

  static Inner = class {
    depth = 1;

    deeper(): number {
      return this.depth + 1;
    }
  };

  add(item: T): void {
    this.items.push(item);
  }

  [key: string]: unknown;

  label = "store";
}

abstract class Shape {
  abstract sides: number;
  abstract area(): number;
}
