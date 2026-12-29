export function inUnits(d, u) {
  function byName(k) { return d[k](); }
  return ['to' + u].map(byName);
}
