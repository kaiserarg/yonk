// Look a member up by the name the caller passes.
export function call(o, key) {
  return o[key]();
}

// The same, but every caller passes a name it writes.
export function pick(o, key) {
  return o[key]();
}
