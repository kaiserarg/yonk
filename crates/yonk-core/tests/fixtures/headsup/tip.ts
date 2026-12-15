import { db } from "./db";

/** Load a user by id, from the cache first. */
export function loadUser(id: string, opts?: LoadOptions): Promise<User> {
  const hit = cache.get(id);
  return hit ?? db.get(id, opts);
}

export interface User {
  id: string;
  name: string;
  email?: string;
  role: Role;
}

export class Cart {
  items: Item[] = [];

  add(item: Item, qty: number): void {
    this.items.push(item);
  }

  total(): bigint {
    return BigInt(this.items.length);
  }
}

export const formatPrice = (cents: number): string => `$${cents / 100}`;
