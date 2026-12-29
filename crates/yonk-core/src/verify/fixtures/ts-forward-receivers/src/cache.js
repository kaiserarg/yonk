let cache = new Map();
export function lookup(k) { return cache.get(k); }
export function reset() { cache.clear(); }
