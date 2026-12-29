// Look a member up by the name the caller passes.
export function call(o, key) {
  return o[key]();
}

// The same, but every caller passes a name it writes.
export function pick(o, key) {
  return o[key]();
}

// Reached through `relay` in another file, which passes its own parameter on.
export function relayed(o, key) {
  return o[key]();
}

// Called through `.call` from another file.
export function applied(o, key) {
  return o[key]();
}

export function wrapped(o, key) { return o[key](); }
