class Store { get(k) { return k; } }
const s = new Store();
export function lookupStore(k) { return s.get(k); }
