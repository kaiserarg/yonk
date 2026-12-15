import { db } from "./db";

/** Load a user by id. */
export function loadUser(id: string, opts?: LoadOptions): Promise<User> {
  return db.get(id, opts);
}

export interface User {
  id: string;
  name: string;
  email?: string;
}

export class Cart {
  items: Item[] = [];

  add(item: Item, qty: number = 1): void {
    this.items.push(item);
  }

  total(): number {
    return this.items.length;
  }
}

export const formatPrice = (cents: number): string => `$${cents / 100}`;

export function legacyTotal(cart: Cart): number {
  return cart.total();
}
