export function fmt(ms) {
  return 'T' + ms;
}

export function pad(n) {
  return String(n).padStart(2, '0');
}

export function span(ms) {
  return ms * 2;
}

export function widgetHelper() {
  return 1;
}

export function plainHelper() {
  return 2;
}
