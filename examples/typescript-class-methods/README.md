# TypeScript: two agents add different methods to one class

Base has a `Cart` class with one method. One agent adds `total()`, the other adds `clear()`, both at the end of the class.

Run it from this folder:

```bash
git merge-file -p -L ours -L base -L theirs ours.ts base.ts theirs.ts
yonk merge -o merged.ts base.ts ours.ts theirs.ts
```

## Git: 1 conflict

`git merge-file` exits 1 (one conflict) and prints:

```ts
export class Cart {
  private items: number[] = [];

  add(price: number): void {
    this.items.push(price);
  }

<<<<<<< ours
  total(): number {
    return this.items.reduce((sum, p) => sum + p, 0);
=======
  clear(): void {
    this.items = [];
>>>>>>> theirs
  }
}
```

## Yonk: clean

`yonk merge` exits 0 and writes this to `merged.ts`:

```ts
export class Cart {
  private items: number[] = [];

  add(price: number): void {
    this.items.push(price);
  }

  total(): number {
    return this.items.reduce((sum, p) => sum + p, 0);
  }

  clear(): void {
    this.items = [];
  }
}
```

Git sees two different insertions at the same line and gives up. Yonk matches the class members by name: `total` exists only in ours and `clear` only in theirs, so it keeps both, in order.

`bash ../run.sh` runs every example and prints the conflict counts side by side.
