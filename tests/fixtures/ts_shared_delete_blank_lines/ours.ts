export class Cache {
  get(key: string): string | undefined {
    return this.map.get(key);
  }

  size(): number {
    return this.map.size;
  }

  set(key: string, value: string): void {
    this.map.set(key, value);
  }

  private map = new Map<string, string>();
}
