export class Cache {
  set(key: string, value: string): void {
    if (key === "") throw new Error("empty key");
    this.map.set(key, value);
  }

  private map = new Map<string, string>();
}
