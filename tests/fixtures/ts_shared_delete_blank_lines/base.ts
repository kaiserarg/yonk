export class Cache {
  get(key: string): string | undefined {
    return this.map.get(key);
  }

  peek(key: string): boolean {
    return this.map.has(key);
  }

  set(key: string, value: string): void {
    this.map.set(key, value);
  }

  private map = new Map<string, string>();
}
